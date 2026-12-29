use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn env_nonempty(key: &str) -> Option<OsString> {
    env::var_os(key).filter(|v| !v.is_empty())
}

pub fn home_dir() -> PathBuf {
    env_nonempty("HOME")
        .or_else(|| env_nonempty("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn default_base_dir() -> PathBuf {
    if let Some(dir) = env_nonempty("INSTAADE_CONFIG_HOME") {
        return PathBuf::from(dir);
    }
    if let Some(xdg) = env_nonempty("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("instaade");
    }
    home_dir().join(".config").join("instaade")
}

pub fn validate_name(name: &str) -> Result<(), String> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return Err(format!(
            "profile name '{name}' must be 1-64 characters long"
        ));
    }
    let first = bytes[0];
    if !(first.is_ascii_alphanumeric() || first == b'_') {
        return Err(format!(
            "profile name '{name}' must start with a letter, digit or '_'"
        ));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(format!(
            "profile name '{name}' may only contain letters, digits, '-', '_' and '.'"
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default)]
    pub created_at: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct ProfilesFile {
    version: u32,
    #[serde(default)]
    profiles: BTreeMap<String, ProfileMeta>,
}

#[derive(Clone)]
pub struct Store {
    pub base_dir: PathBuf,
    pub bin: OsString,
}

pub struct Whoami {
    pub user_id: Option<String>,
    pub email: Option<String>,
}

impl Store {
    pub fn from_env() -> Self {
        Self {
            base_dir: default_base_dir(),
            bin: env_nonempty("INSTAADE_INSTABOX_BIN")
                .unwrap_or_else(|| OsString::from("instabox")),
        }
    }

    pub fn profiles_file(&self) -> PathBuf {
        self.base_dir.join("profiles.json")
    }

    pub fn xdg_home(&self, name: &str) -> PathBuf {
        self.base_dir.join("profiles").join(name)
    }

    pub fn read_profiles(&self) -> Result<BTreeMap<String, ProfileMeta>, String> {
        let path = self.profiles_file();
        let data = match fs::read(&path) {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(BTreeMap::new());
            }
            Err(e) => return Err(format!("could not read {}: {e}", path.display())),
        };
        let parsed: ProfilesFile = serde_json::from_slice(&data)
            .map_err(|e| format!("{} is not valid JSON: {e}", path.display()))?;
        Ok(parsed.profiles)
    }

    pub fn write_profiles(&self, map: &BTreeMap<String, ProfileMeta>) -> Result<(), String> {
        let path = self.profiles_file();
        let file = ProfilesFile {
            version: 1,
            profiles: map.clone(),
        };
        write_json_atomic(&path, &file)
            .map_err(|e| format!("could not write {}: {e}", path.display()))
    }

    pub fn ensure_entry(&self, name: &str) -> Result<(), String> {
        validate_name(name)?;
        create_private_dir(&self.xdg_home(name))
            .map_err(|e| format!("could not create profile folder: {e}"))?;
        let mut map = self.read_profiles()?;
        if let std::collections::btree_map::Entry::Vacant(slot) = map.entry(name.to_string()) {
            slot.insert(ProfileMeta {
                created_at: now_secs(),
                ..ProfileMeta::default()
            });
            self.write_profiles(&map)?;
        }
        Ok(())
    }

    pub fn record_whoami(&self, name: &str) -> Result<Option<Whoami>, String> {
        validate_name(name)?;
        self.ensure_entry(name)?;
        let Some(info) = self.whoami(Some(name)) else {
            return Ok(None);
        };
        let mut map = self.read_profiles()?;
        let entry = map.entry(name.to_string()).or_insert_with(|| ProfileMeta {
            created_at: now_secs(),
            ..ProfileMeta::default()
        });
        entry.user_id = info.user_id.clone();
        entry.email = info.email.clone();
        self.write_profiles(&map)?;
        Ok(Some(info))
    }

    pub fn is_signed_in(&self, name: &str) -> bool {
        fs::metadata(
            self.xdg_home(name)
                .join("instabox")
                .join("credentials.json"),
        )
        .map(|m| m.is_file())
        .unwrap_or(false)
    }

    pub fn apply_profile_env(&self, cmd: &mut Command, profile: Option<&str>) {
        match profile {
            Some(name) => {
                cmd.env("XDG_CONFIG_HOME", self.xdg_home(name))
                    .env_remove("INSTABOX_API_KEY")
                    .env_remove("INSTAADE_PROFILE");
            }
            None => {
                cmd.env_remove("INSTAADE_PROFILE");
            }
        }
    }

    pub fn base_command(&self, profile: Option<&str>) -> Command {
        let mut cmd = Command::new(&self.bin);
        self.apply_profile_env(&mut cmd, profile);
        cmd
    }

    pub fn whoami(&self, profile: Option<&str>) -> Option<Whoami> {
        let mut cmd = self.base_command(profile);
        cmd.arg("whoami")
            .arg("--json")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .stdin(Stdio::null());
        let out = output_with_timeout(&mut cmd, Duration::from_secs(15)).ok()?;
        if !out.status.success() {
            return None;
        }
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
        let user_id = v.get("userId").and_then(|id| {
            if let Some(s) = id.as_str() {
                Some(s.to_string())
            } else if id.is_number() {
                Some(id.to_string())
            } else {
                None
            }
        });
        let email = v.get("email").and_then(|e| e.as_str()).map(str::to_string);
        Some(Whoami { user_id, email })
    }
}

pub fn create_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        create_private_dir(parent)?;
    }
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!(
        ".{}.tmp.{}.{}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id(),
        seq
    ));
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        io::Write::write_all(&mut f, &bytes)?;
        io::Write::write_all(&mut f, b"\n")?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

pub fn output_with_timeout(cmd: &mut Command, timeout: Duration) -> io::Result<Output> {
    cmd.stdin(Stdio::null());
    let mut child = cmd.spawn()?;
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = stdout_pipe.take() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = stderr_pipe.take() {
            let _ = p.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(s) => break s,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    let _ = err_handle.join();
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("command timed out after {}s", timeout.as_secs()),
                    ));
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
    };
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

pub fn exit_status_code(status: &ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    1
}

pub fn is_self_bin(bin: &OsStr) -> bool {
    let Ok(me) = env::current_exe() else {
        return false;
    };
    let Ok(me) = fs::canonicalize(me) else {
        return false;
    };
    if Path::new(bin).components().count() > 1 {
        if let Ok(other) = fs::canonicalize(bin) {
            return me == other;
        }
        return false;
    }
    let current_dir = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let path_env = env::var_os("PATH").unwrap_or_default();
    for dir in env::split_paths(&path_env) {
        let dir = if dir.is_absolute() {
            dir
        } else {
            current_dir.join(dir)
        };
        let candidate = dir.join(bin);
        if let Ok(other) = fs::canonicalize(&candidate)
            && me == other
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_names_are_safe_folder_names() {
        for ok in ["work", "a", "A_1.b-c", "_x", "work-2.example.com"] {
            assert!(validate_name(ok).is_ok(), "{ok} should be valid");
        }
        for bad in [
            "",
            ".",
            "..",
            ".hidden",
            "-x",
            "a/b",
            "a\\b",
            "a b",
            "work@x.io/x",
            "é",
            &"a".repeat(65),
        ] {
            assert!(validate_name(bad).is_err(), "{bad:?} should be invalid");
        }
    }
}
