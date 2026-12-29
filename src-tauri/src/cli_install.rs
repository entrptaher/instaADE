//! Per-user installation of the standalone CLI. Opening Settings is read-only. Only
//! the explicit install action may write an executable or change the user's PATH.
use anyhow::{Context, Result, ensure};
use ring::digest;
use serde::Serialize;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;
use tempfile::NamedTempFile;

pub(crate) fn select(follow: bool, shell: bool) -> Result<crate::cli_shared::Selection> {
    use crate::cli_shared::{Selection, config_dir};
    let dir = config_dir();
    ensure!(dir.is_absolute(), "Cannot find your home folder");
    ensure!(
        follow || !shell,
        "Choose whether instaade should follow first"
    );
    let old = Selection::load(&dir)?;
    if shell && !old.shell {
        #[cfg(unix)]
        platform::enable_instabox(&dirs::home_dir().context("No home directory")?)?;
        #[cfg(windows)]
        anyhow::bail!("The optional instabox shell integration requires zsh, bash or fish.");
    }
    let new = Selection {
        follow,
        shell,
        profile: None,
    };
    new.save(&dir)?;
    Ok(new)
}

const CLI: &[u8] = include_bytes!(env!("INSTAADE_BUNDLED_CLI"));

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    Missing,
    Update,
    NeedsPath,
    External {
        path: String,
    },
    Ready {
        instabox: bool,
        // Optional one-liner for terminals that were open before PATH changed.
        activate: Option<&'static str>,
    },
}

pub fn run(home: &Path, config: &Path, install: bool) -> Result<Status> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ensure!(home.is_absolute(), "Cannot find your home folder");
    let exe = home
        .join(".local/bin")
        .join(format!("instaade{}", std::env::consts::EXE_SUFFIX));
    let receipt = config.join("installed-cli.sha256");
    if let Some(action) = binary_action(&exe, &receipt)? {
        if action == Status::Missing
            && let Some(path) = external(home)
            && path != exe
        {
            return Ok(Status::External {
                path: path.display().to_string(),
            });
        }
        if !install {
            return Ok(action);
        }
        write_binary(&exe, &receipt, action == Status::Update)
            .with_context(|| format!("Could not install {}", exe.display()))?;
    }
    platform::path_status(home, &exe, install)
}

fn external(home: &Path) -> Option<std::path::PathBuf> {
    #[cfg(unix)]
    {
        if let Some(shell) = std::env::var_os("SHELL")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            let mut cmd = crate::process::command(shell);
            cmd.env("HOME", home)
                .current_dir(home)
                .args(["-lic", "command -v instaade"]);
            if let Ok((Some(0), out, _)) =
                crate::process::run_bounded(cmd, std::time::Duration::from_secs(5))
                && let Some(name) = String::from_utf8_lossy(&out).lines().last()
            {
                let path = std::path::PathBuf::from(name);
                if path.is_absolute() && path.is_file() {
                    return Some(path);
                }
            }
        }
    }
    let _ = home;
    which::which("instaade").ok()
}

// Never run a file to discover who installed it. An upgrade may replace only the
// exact bytes this app recorded at its previous install.
fn binary_action(exe: &Path, receipt: &Path) -> Result<Option<Status>> {
    let meta = match fs::symlink_metadata(exe) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Some(Status::Missing)),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.is_file(),
        "Another file or link already exists at {}",
        exe.display()
    );
    let mut f = fs::File::open(exe)?;
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut buf = [0; 16384];
    loop {
        use std::io::Read;
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let hash = hash.finish();
    if hash.as_ref() == digest::digest(&digest::SHA256, CLI).as_ref() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o100 == 0 {
                return Ok(Some(Status::Update));
            }
        }
        return Ok(None);
    }
    ensure!(
        fs::read(receipt).is_ok_and(|old| old == hash.as_ref()),
        "{} already exists. Move it first if you want to install this copy.",
        exe.display()
    );
    Ok(Some(Status::Update))
}

fn write_binary(exe: &Path, receipt: &Path, update: bool) -> Result<()> {
    let bin = exe.parent().unwrap();
    let config = receipt.parent().unwrap();
    fs::create_dir_all(bin)?;
    fs::create_dir_all(config)?;
    let mut tmp = NamedTempFile::new_in(bin)?;
    tmp.write_all(CLI)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    tmp.as_file().sync_all()?;
    if update {
        tmp.persist(exe)?;
    } else {
        tmp.persist_noclobber(exe)?;
    }
    let mut record = NamedTempFile::new_in(config)?;
    record.write_all(digest::digest(&digest::SHA256, CLI).as_ref())?;
    record.persist(receipt)?;
    Ok(())
}

#[cfg(unix)]
mod platform {
    use super::*;
    use crate::process::{command, run_bounded};
    use anyhow::bail;
    use std::env;
    use std::path::PathBuf;
    use std::time::Duration;

    // Append so that installing the wrapper never changes which instabox wins.
    const POSIX: &str = r#"case ":$PATH:" in *:"$HOME/.local/bin":*) ;; *) export PATH="$PATH:$HOME/.local/bin" ;; esac"#;
    const FISH: &str =
        r#"contains -- "$HOME/.local/bin" $PATH; or set -gx PATH $PATH "$HOME/.local/bin""#;
    const PROBE: &str = r#"printf '\000%s\000%s\000%s\000' "$(command -v instaade)" "$(command -v instabox)" "${ZDOTDIR:-}""#;
    const FISH_PROBE: &str = r#"printf '\000%s\000%s\000%s\000' "$(command -s instaade)" "$(command -s instabox)" "$__fish_config_dir""#;

    pub(super) fn path_status(home: &Path, exe: &Path, install: bool) -> Result<Status> {
        let shell = env::var_os("SHELL").map(PathBuf::from).unwrap_or_default();
        configure(home, exe, &shell, install, |flags, probe| {
            let mut cmd = command(&shell);
            cmd.args([flags, probe]).current_dir(home);
            cmd
        })
    }

    // A GUI launch often inherits a minimal PATH. Ask the shell itself, including
    // interactive startup files. NUL delimiters keep startup banners out of the result.
    pub(super) fn configure(
        home: &Path,
        exe: &Path,
        shell: &Path,
        install: bool,
        spawn: impl Fn(&str, &str) -> std::process::Command,
    ) -> Result<Status> {
        let name = shell.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let modes: &[&str] = match name {
            "bash" => &["-ic", "-lic"],
            "zsh" | "fish" => &["-lic"],
            "sh" | "dash" => &["-lc"],
            _ if which::which("instaade").is_ok_and(|p| p == exe) => {
                return Ok(Status::Ready {
                    instabox: which::which("instabox").is_ok(),
                    activate: None,
                });
            }
            _ if !install => return Ok(Status::NeedsPath),
            _ => bail!(
                "Installed ~/.local/bin/instaade. Add ~/.local/bin to PATH in your shell settings."
            ),
        };
        ensure!(shell.is_absolute(), "Cannot find your login shell");
        let (probe, line) = if name == "fish" {
            (FISH_PROBE, FISH)
        } else {
            (PROBE, POSIX)
        };
        let mut activate = None;
        let mut instabox = true;
        for &mode in modes {
            let read = || -> Result<(String, bool, String)> {
                let result = run_bounded(spawn(mode, probe), Duration::from_secs(5));
                let Ok((Some(0), output, _)) = result else {
                    bail!(
                        "Could not check {name}. Add ~/.local/bin to PATH in your shell settings."
                    );
                };
                let mut fields = output.rsplit(|&b| b == 0).skip(1);
                let mut field = || {
                    fields
                        .next()
                        .with_context(|| format!("Could not read PATH from {name}"))
                };
                let config = std::str::from_utf8(field()?)?;
                let instabox = !field()?.is_empty();
                let found = std::str::from_utf8(field()?)?;
                field()?; // Require the leading delimiter too.
                Ok((found.into(), instabox, config.into()))
            };
            let (mut found, mut has_box, config) = read()?;
            if found.is_empty() {
                if !install {
                    return Ok(Status::NeedsPath);
                }
                ensure!(
                    name != "fish" || !config.is_empty(),
                    "Cannot find your fish configuration folder"
                );
                let config = if config.is_empty() {
                    home.to_owned()
                } else {
                    PathBuf::from(config)
                };
                let rc = match (name, mode) {
                    ("zsh", _) => config.join(".zshrc"),
                    ("fish", _) => config.join("config.fish"),
                    ("bash", "-ic") => home.join(".bashrc"),
                    ("bash", _) => [".bash_profile", ".bash_login"]
                        .map(|f| home.join(f))
                        .into_iter()
                        .find(|p| p.is_file())
                        .unwrap_or_else(|| home.join(".profile")),
                    _ => home.join(".profile"),
                };
                append_once(&rc, line)
                    .with_context(|| format!("Could not add ~/.local/bin to {}", rc.display()))?;
                activate = Some(line);
                (found, has_box, _) = read()?;
                ensure!(
                    !found.is_empty(),
                    "Installed ~/.local/bin/instaade. Check PATH in {}.",
                    rc.display()
                );
            }
            ensure!(
                Path::new(&found) == exe
                    || fs::canonicalize(&found)
                        .ok()
                        .is_some_and(|p| fs::canonicalize(exe).ok() == Some(p)),
                "Your shell finds another instaade first at {found}. Use ~/.local/bin/instaade or adjust PATH."
            );
            instabox &= has_box;
        }
        Ok(Status::Ready { instabox, activate })
    }

    // Shell function, never replace instabox or change its home. Installed once,
    // --as-instabox re-reads the user's choice even in already running shells.
    pub(super) fn enable_instabox(home: &Path) -> Result<()> {
        let shell = PathBuf::from(env::var_os("SHELL").unwrap_or_default());
        let name = shell.file_name().and_then(|s| s.to_str()).unwrap_or("");
        ensure!(
            shell.is_absolute() && matches!(name, "zsh" | "bash" | "fish"),
            "Choose zsh, bash or fish for the instabox integration"
        );
        let (script, block) = if name == "fish" {
            (
                r#"printf '\000%s\000' "$__fish_config_dir""#,
                r#"if not functions -q instabox
    function instabox
        if test -x "$HOME/.local/bin/instaade"
            "$HOME/.local/bin/instaade" --as-instabox $argv
        else
            command instabox $argv
        end
    end
end"#,
            )
        } else {
            (
                r#"printf '\000%s\000' "${ZDOTDIR:-}""#,
                r#"case "$(command -v instabox)" in
  /*) instabox() {
    if [ -x "$HOME/.local/bin/instaade" ]; then
      "$HOME/.local/bin/instaade" --as-instabox "$@"
    else
      command instabox "$@"
    fi
  } ;;
esac"#,
            )
        };
        let mut cmd = command(&shell);
        cmd.args(["-lic", script]).current_dir(home);
        let Ok((Some(0), out, _)) = run_bounded(cmd, Duration::from_secs(5)) else {
            bail!("Could not check your shell")
        };
        let path = std::str::from_utf8(
            out.rsplit(|&b| b == 0)
                .nth(1)
                .context("Unknown shell settings")?,
        )?;
        let rc = match name {
            "zsh" => if path.is_empty() {
                home.to_owned()
            } else {
                PathBuf::from(path)
            }
            .join(".zshrc"),
            "fish" => PathBuf::from(path).join("config.fish"),
            _ => home.join(".bashrc"),
        };
        append_once(&rc, block).with_context(|| format!("Unable to update {}", rc.display()))?;
        if name == "bash" {
            let login = [".bash_profile", ".bash_login"]
                .map(|s| home.join(s))
                .into_iter()
                .find(|f| f.is_file())
                .unwrap_or_else(|| home.join(".profile"));
            append_once(&login, block)?;
        }
        Ok(())
    }

    fn append_once(path: &Path, line: &str) -> Result<()> {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        ensure!(path.is_absolute(), "Unknown shell configuration folder");
        if let Ok(meta) = fs::symlink_metadata(path) {
            ensure!(meta.is_file(), "Skipping a link or non-regular file");
        }
        fs::create_dir_all(path.parent().unwrap())?;
        let mut file = fs::OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        file.try_lock()?;
        let mut content = String::new();
        file.read_to_string(&mut content)?;
        if !content.contains(line) {
            file.write_all(format!("\n# InstaADE command line\n{line}\n").as_bytes())?;
        }
        Ok(())
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use windows_registry::{CURRENT_USER, Type};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };

    pub(super) fn path_status(_: &Path, exe: &Path, install: bool) -> Result<Status> {
        let bin = exe
            .parent()
            .unwrap()
            .to_str()
            .context("Invalid home folder")?;
        ensure!(
            !bin.contains(';'),
            "Cannot add a folder containing a semicolon to PATH"
        );
        let ready = Status::Ready {
            instabox: which::which("instabox").is_ok(),
            activate: None,
        };
        if let Ok(found) = which::which("instaade") {
            ensure!(
                found
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&exe.to_string_lossy()),
                "Another instaade is on PATH at {}",
                found.display()
            );
            return Ok(ready);
        }

        // Explorer and an already-running desktop app may have different PATHs.
        // Read only the user's value and preserve any unexpanded %variables%.
        let key = CURRENT_USER.open("Environment")?;
        let (path, expand) = match key.get_value("Path") {
            Ok(value) => {
                let expand = value.ty() == Type::ExpandString;
                (String::try_from(value)?, expand)
            }
            Err(e) if e.code().0 == 0x8007_0002_u32 as i32 => (String::new(), true),
            Err(e) => return Err(e.into()),
        };
        if path.split(';').any(|s| {
            let s = s.trim_matches('"').trim_end_matches('\\');
            s.eq_ignore_ascii_case(bin)
                || (expand && s.eq_ignore_ascii_case(r"%USERPROFILE%\.local\bin"))
        }) {
            return Ok(ready);
        }
        if !install {
            return Ok(Status::NeedsPath);
        }
        let separator = if path.is_empty() || path.ends_with(';') {
            ""
        } else {
            ";"
        };
        let new = format!("{path}{separator}{bin}");
        let key = CURRENT_USER.create("Environment")?;
        if expand {
            key.set_expand_string("Path", new)?;
        } else {
            key.set_string("Path", new)?;
        }
        // SAFETY: the UTF-16 string stays alive for the synchronous broadcast.
        let name: Vec<u16> = "Environment\0".encode_utf16().collect();
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                name.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                1000,
                std::ptr::null_mut(),
            );
        }
        Ok(ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use tempfile::tempdir;

    #[test]
    fn inspecting_is_read_only_and_only_our_own_install_can_be_updated() {
        let home = tempdir().unwrap();
        let config = home.path().join("app");
        let receipt = config.join("installed-cli.sha256");
        let exe = home.path().join(".local/bin/instaade");
        assert_eq!(
            binary_action(&exe, &receipt).unwrap(),
            Some(Status::Missing)
        );
        assert!(!config.exists() && !home.path().join(".local").exists());

        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, b"my command").unwrap();
        assert!(binary_action(&exe, &receipt).is_err());
        assert!(write_binary(&exe, &receipt, false).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"my command");

        fs::write(
            &receipt,
            digest::digest(&digest::SHA256, b"my command").as_ref(),
        )
        .unwrap();
        assert_eq!(binary_action(&exe, &receipt).unwrap(), Some(Status::Update));
        write_binary(&exe, &receipt, true).unwrap();
        assert_eq!(binary_action(&exe, &receipt).unwrap(), None);
        assert_eq!(
            fs::read(&receipt).unwrap(),
            digest::digest(&digest::SHA256, CLI).as_ref()
        );
        fs::write(&exe, b"another command").unwrap();
        assert!(binary_action(&exe, &receipt).is_err());
    }

    #[test]
    fn installed_binary_runs_without_the_desktop_app_or_instabox() {
        let home = tempdir().unwrap();
        let exe = home.path().join(format!(
            ".local/bin/instaade{}",
            std::env::consts::EXE_SUFFIX
        ));
        write_binary(&exe, &home.path().join("app/receipt"), false).unwrap();
        let result = Command::new(exe)
            .args(["profile", "help"])
            .env("HOME", home.path())
            .env_remove("INSTAADE_PROFILE")
            .env("PATH", "")
            .output()
            .unwrap();
        assert!(result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("instaade --profile"));
    }

    #[cfg(unix)]
    mod shell {
        use super::*;
        use std::os::unix::fs::symlink;

        fn check(home: &Path, shell: &str, install: bool) -> Result<Status> {
            let exe = home.join(".local/bin/instaade");
            let shell = Path::new(shell);
            platform::configure(home, &exe, shell, install, |flags, script| {
                let mut cmd = Command::new(shell);
                cmd.env_clear()
                    .env("HOME", home)
                    .env("PATH", "/usr/bin:/bin")
                    .env("SHELL", shell)
                    .env("TERM", "dumb")
                    .env("HISTFILE", "/dev/null")
                    .current_dir(home)
                    .args([flags, script]);
                cmd
            })
        }

        fn installed(home: &Path) {
            write_binary(
                &home.join(".local/bin/instaade"),
                &home.join("app/receipt"),
                false,
            )
            .unwrap();
            symlink("/bin/echo", home.join(".local/bin/instabox")).unwrap();
        }

        #[test]
        fn bash_preserves_existing_settings_and_covers_interactive_and_login_shells() {
            let tmp = tempdir().unwrap();
            let home = tmp.path().join("a home");
            installed(&home);
            fs::write(home.join(".bashrc"), "echo welcome").unwrap();
            fs::write(home.join(".bash_login"), "echo login").unwrap();
            assert_eq!(check(&home, "/bin/bash", false).unwrap(), Status::NeedsPath);
            assert_eq!(
                fs::read_to_string(home.join(".bashrc")).unwrap(),
                "echo welcome"
            );
            assert!(matches!(
                check(&home, "/bin/bash", true).unwrap(),
                Status::Ready {
                    instabox: true,
                    activate: Some(_)
                }
            ));
            assert_eq!(
                check(&home, "/bin/bash", true).unwrap(),
                Status::Ready {
                    instabox: true,
                    activate: None
                }
            );
            for (file, start) in [
                (".bashrc", "echo welcome\n"),
                (".bash_login", "echo login\n"),
            ] {
                let contents = fs::read_to_string(home.join(file)).unwrap();
                assert!(contents.starts_with(start));
                assert_eq!(contents.matches("# InstaADE").count(), 1);
            }
            assert!(!home.join(".bash_profile").exists() && !home.join(".profile").exists());
        }

        #[test]
        fn no_startup_file_edit_when_the_shell_already_finds_the_binary() {
            let tmp = tempdir().unwrap();
            let home = tmp.path();
            installed(home);
            let rc = "export PATH=\"$HOME/.local/bin:$PATH\"\n";
            fs::write(home.join(".bashrc"), rc).unwrap();
            fs::write(home.join(".profile"), ". ~/.bashrc\n").unwrap();
            assert_eq!(
                check(home, "/bin/bash", true).unwrap(),
                Status::Ready {
                    instabox: true,
                    activate: None
                }
            );
            assert_eq!(fs::read_to_string(home.join(".bashrc")).unwrap(), rc);
            assert_eq!(
                fs::read_to_string(home.join(".profile")).unwrap(),
                ". ~/.bashrc\n"
            );
        }

        #[test]
        fn links_and_a_shadowing_command_are_left_alone() {
            let tmp = tempdir().unwrap();
            let home = tmp.path();
            let exe = home.join(".local/bin/instaade");
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            symlink(home.join("missing"), &exe).unwrap();
            assert!(binary_action(&exe, &home.join("receipt")).is_err());
            fs::remove_file(exe).unwrap();
            installed(home);
            fs::write(home.join("settings"), "").unwrap();
            symlink(home.join("settings"), home.join(".bashrc")).unwrap();
            assert!(check(home, "/bin/bash", true).is_err());
            assert_eq!(fs::read_to_string(home.join("settings")).unwrap(), "");
            symlink("/bin/echo", home.join("instaade")).unwrap();
            let line = "export PATH=\"$HOME:$PATH\"\n";
            fs::write(home.join("settings"), line).unwrap();
            assert!(
                check(home, "/bin/bash", true)
                    .unwrap_err()
                    .to_string()
                    .contains("another instaade")
            );
            assert_eq!(fs::read_to_string(home.join("settings")).unwrap(), line);
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn zsh_uses_the_shells_actual_zdotdir_and_checks_again() {
            let tmp = tempdir().unwrap();
            let home = tmp.path();
            installed(home);
            fs::write(home.join(".zshenv"), "export ZDOTDIR=\"$HOME/my config\"\n").unwrap();
            assert!(matches!(
                check(home, "/bin/zsh", true).unwrap(),
                Status::Ready {
                    instabox: true,
                    activate: Some(_)
                }
            ));
            assert!(home.join("my config/.zshrc").is_file());
            assert!(!home.join(".zshrc").exists());
            assert_eq!(
                check(home, "/bin/zsh", false).unwrap(),
                Status::Ready {
                    instabox: true,
                    activate: None
                }
            );
        }
    }
}
