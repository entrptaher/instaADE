//! Lifecycle of the local account connections. Stopping the listener never
//! cancels a command that already owns a private stream, or signs a user out.
use crate::{accounts::Accounts, cli_bridge};
use anyhow::{Result, bail};
use serde::Deserialize;
use std::{path::PathBuf, sync::Arc};
use tokio::{sync::Mutex, task::JoinHandle};

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Status,
    Start,
    Stop,
    Restart,
}

pub struct Hub(Mutex<Mode>);

enum Mode {
    Owner {
        dir: PathBuf,
        listener: Option<JoinHandle<Result<()>>>,
    },
    #[cfg(all(target_os = "macos", debug_assertions))]
    Dev {
        dir: PathBuf,
        users: Vec<(i64, Arc<crate::app::Core>)>,
        links: Vec<crate::local_dev::Link>,
    },
}

impl Hub {
    pub fn owner(dir: PathBuf) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Mode::Owner {
            dir,
            listener: None,
        })))
    }

    #[cfg(all(target_os = "macos", debug_assertions))]
    pub(crate) fn dev(
        dir: PathBuf,
        accounts: &Accounts,
        links: Vec<crate::local_dev::Link>,
    ) -> Arc<Self> {
        let users = links
            .iter()
            .map(|l| l.account.user_id)
            .zip(accounts.cores())
            .collect();
        Arc::new(Self(Mutex::new(Mode::Dev { dir, users, links })))
    }

    pub async fn control(&self, action: Action, accounts: &Arc<Accounts>) -> Result<bool> {
        let mut mode = self.0.lock().await;
        match &mut *mode {
            Mode::Owner { dir, listener } => {
                if listener.as_ref().is_some_and(|t| t.is_finished()) {
                    listener.take().unwrap().await??;
                }
                if matches!(action, Action::Stop | Action::Restart)
                    && let Some(task) = listener.take()
                {
                    task.abort();
                    let _ = task.await;
                }
                if matches!(action, Action::Start | Action::Restart) && listener.is_none() {
                    let (ready, bound) = tokio::sync::oneshot::channel();
                    let (dir, accounts) = (dir.clone(), accounts.clone());
                    let task = tokio::spawn(async move {
                        cli_bridge::listen_ready(&dir, accounts, Some(ready)).await
                    });
                    if bound.await.is_err() {
                        task.await??;
                        bail!("The account hub stopped before it was ready.");
                    }
                    *listener = Some(task);
                }
                Ok(listener.is_some())
            }
            #[cfg(all(target_os = "macos", debug_assertions))]
            Mode::Dev { dir, users, links } => {
                if action == Action::Status {
                    if links.is_empty() {
                        return Ok(false);
                    }
                    let path = dir.clone();
                    let active = tokio::task::spawn_blocking(move || {
                        crate::local_dev::signed_in_users(&path)
                    })
                    .await?;
                    if links.iter().all(|link| link.alive())
                        && active.is_ok_and(|ids| users.iter().all(|(id, _)| ids.contains(id)))
                    {
                        return Ok(true);
                    }
                    for (_, core) in users.iter() {
                        core.disconnect_dev();
                    }
                    links.clear();
                    return Ok(false);
                }
                if users.iter().any(|(_, c)| {
                    c.state()
                        .progress
                        .is_some_and(|p| p.error.is_none() && p.step != "done")
                }) {
                    bail!("Wait for sandbox setup to finish first.");
                }
                if action == Action::Stop {
                    for (_, core) in users.iter() {
                        core.disconnect_dev();
                    }
                    links.clear();
                    return Ok(false);
                }
                // Rebuild every session before replacing any. Preview's selected
                // account can change the order of the list between calls.
                let dir = dir.clone();
                let next =
                    tokio::task::spawn_blocking(move || crate::local_dev::connect(&dir)).await??;
                let plans = users
                    .iter()
                    .map(|(user, core)| {
                        let link = next
                            .iter()
                            .find(|l| l.account.user_id == *user)
                            .ok_or_else(|| {
                                anyhow::anyhow!(
                                    "Accounts changed. Reopen Dev to load the new list."
                                )
                            })?;
                        Ok((core, link.connection()?))
                    })
                    .collect::<Result<Vec<_>>>()?;
                if plans.len() != next.len() {
                    bail!("Accounts changed. Reopen Dev to load the new list.");
                }
                for (core, connection) in plans {
                    core.connect_dev(connection);
                }
                *links = next;
                for (_, core) in users.iter() {
                    let c = core.clone();
                    tokio::spawn(async move {
                        c.refresh(true).await;
                    });
                }
                Ok(true)
            }
        }
    }
}
