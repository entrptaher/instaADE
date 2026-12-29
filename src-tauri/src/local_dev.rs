//! Local macOS development only. Preview remains the sole owner of the
//! account sessions. Dev uses the same scoped local API as the CLI, keeping
//! the control stream open for the lifetime of each account.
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

pub(crate) struct Link {
    pub account: Account,
    pub base: Url,
    key: String,
    _connection: UnixStream,
}

impl Link {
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
            let base = Url::parse(&format!("http://127.0.0.1:{port}/"))?;
            Ok(Link {
                account,
                base,
                key,
                _connection: connection,
            })
        })
        .collect()
}
