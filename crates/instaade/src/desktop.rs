//! One private control connection pins a desktop account for a command.
//! The child receives a temporary loopback key, never the desktop credential.
use crate::profiles::{Store, create_private_dir, output_with_timeout};
use crate::shared::{Account, Answer, Request};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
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

pub fn list(store: &Store, args: &[std::ffi::OsString], machines: bool) -> Result<i32, String> {
    let mut json_out = false;
    let mut org = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--json") => json_out = true,
            Some("--all" | "--all-profiles") if machines => {}
            Some("--org") if machines => {
                org = Some(
                    it.next()
                        .and_then(|a| a.to_str())
                        .ok_or("--org needs a workspace")?,
                )
            }
            _ => {
                return Err(format!(
                    "Unsupported listing option: {}",
                    arg.to_string_lossy()
                ));
            }
        }
    }
    let mut seen = HashSet::new();
    let mut unavailable = BTreeMap::new();
    let mut rows = Vec::new();
    let mut errors = vec![];
    let mut add = |source: &Store,
                   profile: Option<&str>,
                   email: &str,
                   orgs: &BTreeMap<String, String>|
     -> Result<(), String> {
        let boxes = query(source, profile, &["ls"])?;
        for m in boxes.as_array().ok_or("Invalid machine list")? {
            let org_id = m["orgId"].as_str().unwrap_or("");
            let org_name = orgs.get(org_id).map(String::as_str).unwrap_or(org_id);
            if org.is_some_and(|o| o != org_id && o != org_name) {
                continue;
            }
            rows.push(json!({"account":email,"profile":profile,"org":org_name,"orgId":org_id,"id":m["id"],"name":m["name"],"state":m["state"]}))
        }
        Ok(())
    };
    let mut identities = vec![];
    let choice = crate::shared::Selection::load(&store.base_dir).map_err(|e| e.to_string())?;
    let desktop = accounts(store)?;
    for a in &desktop {
        let id = a.user_id.to_string();
        let label = if a.login.contains('@') {
            a.login.clone()
        } else {
            format!("@{}", a.login)
        };
        identities.push(
            json!({"profile":label,"email":a.login,"userId":id,"desktop":true,
            "desktopSignedIn":a.signed_in,"selected":a.selected,"signedIn":a.signed_in,
            "aliases":[],"workspaces":a.orgs.values().collect::<Vec<_>>()}),
        );
        if !a.signed_in {
            unavailable.insert(
                id,
                format!("{}: unlock Keychain or sign in through InstaADE", a.login),
            );
            continue;
        }
        if machines
            && let Err(e) = connect(store, a).and_then(|s| add(&s, Some(&label), &a.login, &a.orgs))
        {
            unavailable.insert(id, format!("{}: {e}", a.login));
            continue;
        }
        seen.insert(id);
    }
    let profiles = store.read_profiles()?;
    for (name, meta) in profiles.iter().filter(|(_, p)| p.desktop) {
        if let Some(existing) = identities
            .iter_mut()
            .find(|a| a["userId"].as_str() == meta.user_id.as_deref())
        {
            if !existing["aliases"].is_array() {
                existing["aliases"] = json!([]);
            }
            existing["aliases"]
                .as_array_mut()
                .unwrap()
                .push(json!(name));
        } else {
            identities.push(json!({"profile":name,"email":meta.email,"userId":meta.user_id,"signedIn":false,"workspaces":[]}));
            if machines {
                errors.push(format!(
                    "{name}: open InstaADE to reach this desktop account"
                ));
            }
        }
    }
    let native = std::iter::once(None).chain(
        profiles
            .iter()
            .filter(|(_, p)| !p.desktop)
            .map(|(k, _)| Some(k.as_str())),
    );
    for profile in native {
        let label = profile.unwrap_or("@default");
        if profile.is_none() && !store.has_default_login() {
            continue;
        }
        let Some(me) = store.whoami(profile) else {
            if profile.is_some() || store.has_default_login() {
                errors.push(format!("{label}: sign-in unavailable"));
                let email = profile.and_then(|p| profiles[p].email.as_deref());
                identities
                    .push(json!({"profile":label,"email":email,"signedIn":false,"workspaces":[]}));
            }
            continue;
        };
        let email = me.email.as_deref().unwrap_or(label);
        let id = me.user_id.clone().unwrap_or_else(|| email.to_string());
        // The same user may be signed in via Keychain and an independent
        // CLI home. Keep one row even when just one of those is usable.
        let mut prior = identities.iter_mut().find(|r| r["userId"] == id);
        if let Some(existing) = prior.as_deref_mut() {
            if !existing["aliases"].is_array() {
                existing["aliases"] = json!([]);
            }
            existing["aliases"]
                .as_array_mut()
                .unwrap()
                .push(json!(label));
        }
        if !seen.insert(id.clone()) {
            continue;
        }
        unavailable.remove(&id);
        let data = query(store, profile, &["workspace", "ls"]).unwrap_or(Value::Null);
        let orgs: BTreeMap<String, String> = data
            .get("orgs")
            .unwrap_or(&data)
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| Some((o["id"].as_str()?.into(), o["name"].as_str()?.into())))
            .collect();
        if let Some(existing) = prior {
            existing["signedIn"] = json!(true);
            existing["workspaces"] = json!(orgs.values().collect::<Vec<_>>());
        } else {
            identities.push(json!({"profile":label,"email":email,"userId":id,"desktop":false,"signedIn":true,"workspaces":orgs.values().collect::<Vec<_>>()}));
        }
        if machines && let Err(e) = add(store, profile, email, &orgs) {
            errors.push(format!("{label}: {e}"))
        }
    }
    if machines {
        errors.extend(unavailable.into_values());
    }
    let selected = if choice.follow {
        "@desktop"
    } else {
        choice.profile.as_deref().unwrap_or("@default")
    };
    for row in &mut identities {
        row["active"] = json!(if selected == "@desktop" {
            row["selected"] == true
        } else {
            row["profile"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(selected))
                || row["aliases"]
                    .as_array()
                    .is_some_and(|v| v.contains(&json!(selected)))
        });
    }
    let data = if machines { rows } else { identities };
    if json_out {
        println!("{}", json!(data));
    } else if machines {
        println!(
            "{:<28}  {:<26}  {:<14}  MACHINE",
            "ACCOUNT", "WORKSPACE", "STATE"
        );
        for r in data {
            let get = |f: &str| r[f].as_str().unwrap_or("-");
            println!(
                "{:<28}  {:<26}  {:<14}  {}",
                get("account"),
                get("org"),
                get("state"),
                get("name")
            )
        }
    } else {
        println!("  {:<28}  {:<25}  WORKSPACES", "ACCOUNT", "OTHER NAMES");
        for r in data {
            let values = |k: &str| {
                r[k].as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let mut names = values("aliases");
            if r["desktop"] != true {
                if !names.is_empty() {
                    names.insert_str(0, ", ")
                }
                names.insert_str(0, r["profile"].as_str().unwrap_or("-"));
            }
            let aliases = names;
            let status = if r["signedIn"] == true {
                values("workspaces")
            } else {
                "Sign in required".to_string()
            };
            println!(
                "{} {:<28}  {:<25}  {}",
                if r["active"] == true { "*" } else { " " },
                r["email"].as_str().unwrap_or("-"),
                aliases,
                status
            );
        }
    }
    for message in &errors {
        eprintln!("instaade: {message}")
    }
    Ok(if errors.is_empty() { 0 } else { 1 })
}
