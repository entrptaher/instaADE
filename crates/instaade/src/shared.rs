//! Protocol and preferences shared with the desktop. No cloud credentials in this file.
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
};

pub fn config_dir() -> PathBuf {
    let path = |k| env::var_os(k).filter(|s| !s.is_empty()).map(PathBuf::from);
    path("INSTAADE_CONFIG_HOME").unwrap_or_else(|| {
        path("XDG_CONFIG_HOME")
            .unwrap_or_else(|| {
                path(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                    .unwrap_or_default()
                    .join(".config")
            })
            .join("instaade")
    })
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Selection {
    pub follow: bool,
    pub shell: bool,
    pub profile: Option<String>,
}

impl Selection {
    pub fn load(dir: &Path) -> io::Result<Self> {
        match fs::read(dir.join("selection.json")) {
            Ok(b) => Ok(serde_json::from_slice(&b)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        use std::io::Write;
        fs::create_dir_all(dir)?;
        let mut f = tempfile::NamedTempFile::new_in(dir)?;
        f.write_all(&serde_json::to_vec(self)?)?;
        f.as_file().sync_all()?;
        f.persist(dir.join("selection.json"))?;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub user_id: i64,
    pub login: String,
    pub selected: bool,
    pub signed_in: bool,
    pub orgs: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
pub struct Request {
    pub user: Option<i64>,
    #[cfg(windows)]
    pub nonce: String,
}

#[derive(Serialize, Deserialize)]
pub enum Answer {
    Accounts(Vec<Account>),
    Connected { port: u16, key: String },
    Unavailable,
}

#[cfg(windows)]
#[derive(Serialize, Deserialize)]
pub struct Endpoint {
    pub port: u16,
    pub nonce: String,
}
