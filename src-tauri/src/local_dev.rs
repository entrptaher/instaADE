//! Local macOS development only. Preview remains the sole owner of the
//! account sessions. Dev uses the same scoped local API as the CLI, keeping
//! the control stream open for the lifetime of each account.
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::{
    fs::{FileTypeExt, MetadataExt},
    net::UnixStream,
};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::auth::{MemoryStore, Session};
use crate::cli_shared::{Account, Answer, Request};
use anyhow::{Context, Result, ensure};
use url::Url;

/// Preview owns this file. Never run the normal store's legacy migration on it:
/// an unscoped list cannot safely be attributed to any of the linked users.
fn paired_ids(path: &Path, user: i64) -> Result<HashSet<String>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        Err(e) => return Err(e.into()),
    };
    let mut users: HashMap<String, HashSet<String>> = serde_json::from_slice(&bytes)?;
    Ok(users.remove(&user.to_string()).unwrap_or_default())
}

pub(crate) async fn pairings(user: i64) -> Result<HashSet<String>> {
    tokio::task::spawn_blocking(move || {
        let path = dirs::config_dir()
            .context("Missing app configuration directory")?
            .join("sh.instabox.bridge.preview/connected.json");
        paired_ids(&path, user)
    })
    .await?
}

pub(crate) struct Link {
    pub account: Account,
    pub base: Url,
    key: String,
    connection: UnixStream,
}

impl Link {
    // After the one response this stream stays silent until the owner exits.
    pub fn alive(&self) -> bool {
        let mut stream = &self.connection;
        matches!(stream.read(&mut [0]), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
    }

    pub fn connection(&self) -> Result<(Arc<Session>, crate::api::Client)> {
        let session = Arc::new(self.session());
        let client = crate::api::Client::from_preview(self.base.clone(), session.clone())?;
        Ok((session, client))
    }

    pub fn session(&self) -> Session {
        Session::load_from(
            &self.base,
            Some(self.key.clone()),
            Arc::new(MemoryStore::default()),
        )
        .expect("validated local session")
    }
}

fn request(dir: &Path, user: Option<i64>) -> Result<(UnixStream, Answer)> {
    let socket = dir.join("desktop.sock");
    let meta = socket.symlink_metadata()?;
    // SAFETY: geteuid takes no arguments.
    let uid = unsafe { libc::geteuid() };
    ensure!(
        meta.file_type().is_socket() && meta.uid() == uid && meta.mode() & 0o077 == 0,
        "Expected a private Preview socket owned by this user"
    );
    let mut connection = UnixStream::connect(socket)?;
    connection.set_read_timeout(Some(Duration::from_secs(5)))?;
    connection.set_write_timeout(Some(Duration::from_secs(5)))?;
    serde_json::to_writer(&connection, &Request { user })?;
    connection.write_all(b"\n")?;
    let mut line = String::new();
    BufReader::new((&mut connection).take(2 * 1024 * 1024)).read_line(&mut line)?;
    Ok((connection, serde_json::from_str(&line)?))
}

pub(crate) fn signed_in_users(dir: &Path) -> Result<HashSet<i64>> {
    let (_, Answer::Accounts(rows)) = request(dir, None)? else {
        anyhow::bail!("No account list");
    };
    Ok(rows
        .into_iter()
        .filter(|a| a.signed_in)
        .map(|a| a.user_id)
        .collect())
}

pub(crate) fn connect(dir: &Path) -> Result<Vec<Link>> {
    let (_, Answer::Accounts(mut accounts)) = request(dir, None)
        .context("Open the signed-in InstaADE Preview before starting InstaADE Dev")?
    else {
        anyhow::bail!("Expected a list of Preview accounts")
    };
    accounts.retain(|a| a.signed_in);
    ensure!(!accounts.is_empty(), "Sign in to InstaADE Preview first");
    accounts.sort_by_key(|a| !a.selected);
    accounts
        .into_iter()
        .map(|account| {
            let (connection, Answer::Connected { port, key }) =
                request(dir, Some(account.user_id))?
            else {
                anyhow::bail!("An account changed during startup. Reopen InstaADE Dev.")
            };
            ensure!(
                port != 0 && key.starts_with("ibk_"),
                "Invalid local endpoint"
            );
            connection.set_nonblocking(true)?;
            let base = Url::parse(&format!("http://127.0.0.1:{port}/"))?;
            Ok(Link {
                account,
                base,
                key,
                connection,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_reads_only_the_matching_preview_user_without_migrating_or_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connected.json");
        assert!(paired_ids(&path, 7).unwrap().is_empty());
        assert!(!path.exists());
        let saved = r#"{"7":["one"],"8":["two"]}"#;
        std::fs::write(&path, saved).unwrap();
        assert_eq!(paired_ids(&path, 7).unwrap(), HashSet::from(["one".into()]));
        assert_eq!(paired_ids(&path, 8).unwrap(), HashSet::from(["two".into()]));
        assert!(paired_ids(&path, 9).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
        let legacy = r#"["one","two"]"#;
        std::fs::write(&path, legacy).unwrap();
        assert!(paired_ids(&path, 7).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), legacy);
    }
}
