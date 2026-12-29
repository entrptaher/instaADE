//! One private control connection pins a desktop account for a command.
//! The child receives a temporary loopback key, never the desktop credential.
use crate::profiles::{Store, create_private_dir, output_with_timeout};
use crate::shared::{Account, Answer, Request};
use serde_json::Value;
use std::io::{self, BufRead, BufReader, Read, Write};
#[cfg(windows)]
use std::net::TcpStream as Stream;
#[cfg(unix)]
use std::os::unix::net::UnixStream as Stream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

pub struct Session {
    _stream: Stream,
    pub user: i64,
    home: PathBuf,
    url: String,
    key: String,
}

impl Session {
    pub fn apply(&self, cmd: &mut Command) {
        cmd.env_remove("INSTAADE_PROFILE")
            .env("XDG_CONFIG_HOME", &self.home)
            .env("INSTABOX_SERVER", &self.url)
            .env("INSTABOX_API_URL", &self.url)
            .env("INSTABOX_API", &self.url)
            .env("INSTABOX_API_KEY", &self.key)
            .env("INSTABOX_NO_TELEMETRY", "1")
            .env("INSTABOX_NO_UPDATE_CHECK", "1");
    }
}

fn request(base: &Path, user: Option<i64>) -> io::Result<(Stream, Answer)> {
    #[cfg(unix)]
    let mut stream = {
        let path = base.join("desktop.sock");
        std::fs::symlink_metadata(&path)?;
        Stream::connect(path)?
    };
    #[cfg(windows)]
    let endpoint: crate::shared::Endpoint =
        serde_json::from_slice(&std::fs::read(base.join("desktop.json"))?)?;
    #[cfg(windows)]
    let mut stream = Stream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], endpoint.port)),
        Duration::from_secs(2),
    )?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let req = Request {
        user,
        #[cfg(windows)]
        nonce: endpoint.nonce,
    };
    serde_json::to_writer(&mut stream, &req)?;
    stream.write_all(b"\n")?;
    let mut line = String::new();
    BufReader::new((&mut stream).take(2 * 1024 * 1024)).read_line(&mut line)?;
    Ok((stream, serde_json::from_str(&line)?))
}

pub fn accounts(store: &Store) -> Result<Vec<Account>, String> {
    match request(&store.base_dir, None) {
        Ok((_, Answer::Accounts(a))) => Ok(a),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(vec![])
        }
        Err(e) => Err(format!("Could not reach InstaADE: {e}")),
        _ => Err("Unexpected response from InstaADE".into()),
    }
}

pub fn resolve(store: &Store, selector: &str) -> Result<Account, String> {
    let matches: Vec<_> = accounts(store)?
        .into_iter()
        .filter(|a| match selector {
            "@desktop" => a.selected,
            name => {
                a.login.eq_ignore_ascii_case(name)
                    || name
                        .strip_prefix('@')
                        .is_some_and(|n| a.login.eq_ignore_ascii_case(n))
            }
        })
        .collect();
    match matches.as_slice() {
        [a] if a.signed_in => Ok(a.clone()),
        [a] => Err(format!("Finish signing in to {} in InstaADE.", a.login)),
        [] => Err(format!(
            "No desktop account for {selector}. Open InstaADE and check the account menu."
        )),
        _ => Err(format!("Ambiguous desktop account {selector}")),
    }
}

pub fn connect(store: &Store, account: &Account) -> Result<Store, String> {
    if !account.signed_in {
        return Err(format!("{} needs sign-in", account.login));
    }
    let user = account.user_id;
    let (stream, answer) = request(&store.base_dir, Some(user))
        .map_err(|e| format!("Desktop connection failed: {e}"))?;
    let Answer::Connected { port, key } = answer else {
        return Err("Desktop account changed. Try again.".into());
    };
    let home = store.base_dir.join("accounts").join(user.to_string());
    if home.is_symlink() || home.join("instabox").is_symlink() {
        return Err("Linked account directory refused".into());
    }
    create_private_dir(&home).map_err(|e| e.to_string())?;
    let mut attached = store.clone();
    attached.desktop = Some(Arc::new(Session {
        _stream: stream,
        user,
        home,
        url: format!("http://127.0.0.1:{port}"),
        key,
    }));
    Ok(attached)
}

pub(crate) fn query(store: &Store, profile: Option<&str>, args: &[&str]) -> Result<Value, String> {
    let mut cmd = store.base_command(profile);
    cmd.args(args)
        .arg("--json")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = output_with_timeout(&mut cmd, Duration::from_secs(45)).map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "instabox {} failed with {}",
            args.join(" "),
            out.status
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}
