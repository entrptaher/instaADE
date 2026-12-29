use crate::{
    desktop,
    profiles::{Store, Whoami},
    shared::{Account, Selection},
    terminal::{self, Loading},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsString,
    io::{self, IsTerminal},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};

type Workspaces = BTreeMap<String, String>;

#[derive(Default)]
struct Options<'a> {
    json: bool,
    org: Option<&'a str>,
    interactive: bool,
    quiet: bool,
}

impl<'a> Options<'a> {
    fn parse(args: &'a [OsString], machines: bool) -> Result<Self, String> {
        let mut options = Self::default();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            match arg.to_str() {
                Some("--json") => options.json = true,
                Some("--no-progress") => options.quiet = true,
                Some("--interactive" | "-i") if machines => options.interactive = true,
                Some("--all" | "--all-profiles") if machines => {}
                Some("--org") if machines => {
                    options.org = Some(
                        it.next()
                            .and_then(|v| v.to_str())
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
        if options.interactive
            && (options.json || !terminal::available() || !io::stdin().is_terminal())
        {
            return Err(
                "--interactive requires a terminal and cannot be combined with --json".into(),
            );
        }
        Ok(options)
    }
}

// Bound the number of concurrent instabox children. Only the calling thread
// renders. Return results in registration order for deterministic JSON/pipes.
fn gather<T: Sync, R: Send>(
    jobs: &[T],
    work: impl Fn(&T) -> R + Sync,
    mut ready: impl FnMut(usize, &R),
) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel();
    thread::scope(|scope| {
        for _ in 0..jobs.len().min(4) {
            let (tx, work, next) = (tx.clone(), &work, &next);
            scope.spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(i) else { break };
                    if tx.send((i, work(job))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        let mut results = Vec::with_capacity(jobs.len());
        for (i, value) in rx {
            ready(i, &value);
            results.push((i, value));
        }
        results.sort_unstable_by_key(|v| v.0);
        results.into_iter().map(|(_, v)| v).collect()
    })
}

fn label(a: &Account) -> String {
    if a.login.contains('@') {
        a.login.clone()
    } else {
        format!("@{}", a.login)
    }
}

fn machines(
    store: &Store,
    profile: Option<&str>,
    email: &str,
    orgs: &Workspaces,
    filter: Option<&str>,
) -> Result<Vec<Value>, String> {
    let boxes = desktop::query(store, profile, &["ls"])?;
    let mut rows = vec![];
    for m in boxes.as_array().ok_or("Invalid machine list")? {
        let org_id = m["orgId"].as_str().unwrap_or("");
        let org_name = orgs.get(org_id).map(String::as_str).unwrap_or(org_id);
        if filter.is_some_and(|o| o != org_id && o != org_name) {
            continue;
        }
        rows.push(json!({"account":email,"profile":profile,"org":org_name,"orgId":org_id,"id":m["id"],"name":m["name"],"state":m["state"]}));
    }
    Ok(rows)
}

fn workspaces(store: &Store, profile: Option<&str>) -> Workspaces {
    let data = desktop::query(store, profile, &["workspace", "ls"]).unwrap_or(Value::Null);
    data.get("orgs")
        .unwrap_or(&data)
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| Some((o["id"].as_str()?.into(), o["name"].as_str()?.into())))
        .collect()
}

enum Check<'a> {
    Desktop(&'a Account),
    Native(Option<&'a str>),
}

enum Checked<'a> {
    Desktop(&'a Account, Result<Vec<Value>, String>),
    Native(Option<&'a str>, Option<Whoami>),
}

struct Native<'a> {
    profile: Option<&'a str>,
    email: String,
    index: usize,
}

pub fn list(store: &Store, args: &[OsString], show_machines: bool) -> Result<i32, String> {
    let opts = Options::parse(args, show_machines)?;
    let loading = Loading::new(opts.json, !opts.quiet);
    let choice = Selection::load(&store.base_dir).map_err(|e| e.to_string())?;
    let accounts = desktop::accounts(store)?;
    let profiles = store.read_profiles()?;
    let mut jobs: Vec<_> = accounts.iter().map(Check::Desktop).collect();
    if store.has_default_login() {
        jobs.push(Check::Native(None))
    }
    for (name, p) in &profiles {
        if !p.desktop {
            jobs.push(Check::Native(Some(name)))
        }
    }

    let mut errors = vec![];
    let mut unavailable = BTreeMap::new();
    let mut rows = vec![];
    let mut identities = vec![];
    let mut seen = HashSet::new();
    let mut pending = Vec::new();
    // A default login may also be a desktop account. Check its identity at
    // the same time as the desktop fetches and query its machines only once.
    let mut remaining: BTreeMap<_, _> = jobs
        .iter()
        .enumerate()
        .map(|(i, j)| {
            (
                i,
                match j {
                    Check::Desktop(a) => a.login.as_str(),
                    Check::Native(profile) => profile.unwrap_or("default CLI"),
                },
            )
        })
        .collect();
    loading.phase(
        jobs.len(),
        if show_machines {
            "Checking logins and machines"
        } else {
            "Checking sign-ins"
        },
    );
    let checks = gather(
        &jobs,
        |job| match job {
            Check::Desktop(a) => {
                let result = if !a.signed_in {
                    Err("unlock Keychain or sign in through InstaADE".to_owned())
                } else if show_machines {
                    desktop::connect(store, a)
                        .and_then(|s| machines(&s, Some(&label(a)), &a.login, &a.orgs, opts.org))
                } else {
                    Ok(vec![])
                };
                Checked::Desktop(a, result)
            }
            Check::Native(p) => Checked::Native(*p, store.whoami(*p)),
        },
        |i, result| {
            remaining.remove(&i);
            loading.completed(last(&remaining));
            if !opts.interactive
                && let Checked::Desktop(a, Ok(group)) = result
            {
                loading.show_account(&a.login, group);
            }
        },
    );
    for check in checks {
        match check {
            Checked::Desktop(a, result) => {
                let id = a.user_id.to_string();
                identities.push(
                    json!({"profile":label(a),"email":a.login,"userId":id,"desktop":true,
                    "desktopSignedIn":a.signed_in,"selected":a.selected,"signedIn":a.signed_in,
                    "aliases":[],"workspaces":a.orgs.values().collect::<Vec<_>>()}),
                );
                match result {
                    Ok(group) => {
                        rows.extend(group);
                        seen.insert(id);
                    }
                    Err(err) => {
                        unavailable.insert(id, format!("{}: {err}", a.login));
                    }
                }
            }
            Checked::Native(profile, me) => {
                let label = profile.unwrap_or("@default");
                let Some(me) = me else {
                    errors.push(format!("{label}: sign-in unavailable"));
                    let email = profile.and_then(|p| profiles[p].email.as_deref());
                    identities.push(
                        json!({"profile":label,"email":email,"signedIn":false,"workspaces":[]}),
                    );
                    continue;
                };
                let email = me.email.unwrap_or_else(|| label.to_owned());
                let id = me.user_id.unwrap_or_else(|| email.clone());
                let index = if let Some(i) = identities.iter().position(|r| r["userId"] == id) {
                    identities[i]["aliases"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!(label));
                    i
                } else {
                    identities.push(json!({"profile":label,"email":email,"userId":id,"desktop":false,"signedIn":true,"aliases":[],"workspaces":[]}));
                    identities.len() - 1
                };
                if seen.insert(id.clone()) {
                    unavailable.remove(&id);
                    pending.push(Native {
                        profile,
                        email,
                        index,
                    });
                }
            }
        }
    }
    // Use another valid login for the same user if Keychain wasn't available.
    let mut remaining: BTreeMap<_, _> = pending
        .iter()
        .enumerate()
        .map(|(i, j)| (i, j.email.as_str()))
        .collect();
    loading.phase(
        pending.len(),
        if show_machines {
            "Reading workspaces and machines"
        } else {
            "Reading workspaces"
        },
    );
    let results = gather(
        &pending,
        |job| {
            let orgs = workspaces(store, job.profile);
            let result = if show_machines {
                machines(store, job.profile, &job.email, &orgs, opts.org)
            } else {
                Ok(vec![])
            };
            (orgs, result)
        },
        |i, (_, result)| {
            remaining.remove(&i);
            loading.completed(last(&remaining));
            if !opts.interactive
                && let Ok(group) = result
            {
                loading.show_account(&pending[i].email, group)
            }
        },
    );
    for (job, (orgs, result)) in pending.into_iter().zip(results) {
        let row = &mut identities[job.index];
        row["signedIn"] = json!(true);
        row["workspaces"] = json!(orgs.values().collect::<Vec<_>>());
        match result {
            Ok(group) => rows.extend(group),
            Err(e) => errors.push(format!("{}: {e}", job.email)),
        }
    }
    for (name, meta) in profiles.iter().filter(|(_, p)| p.desktop) {
        if let Some(existing) = identities
            .iter_mut()
            .find(|a| a["userId"].as_str() == meta.user_id.as_deref() && a["desktop"] == true)
        {
            existing["aliases"]
                .as_array_mut()
                .unwrap()
                .push(json!(name));
        } else {
            identities.push(json!({"profile":name,"email":meta.email,"userId":meta.user_id,"signedIn":false,"workspaces":[]}));
            if show_machines {
                errors.push(format!(
                    "{name}: open InstaADE to reach this desktop account"
                ));
            }
        }
    }
    if show_machines {
        errors.extend(unavailable.into_values());
    }
    loading.finish();
    if show_machines && loading.pretty {
        loading.summary(&rows, seen.len(), !errors.is_empty(), opts.org);
        if opts.interactive && !rows.is_empty() {
            terminal::browse(&rows)?;
        }
    } else {
        print_data(identities, rows, show_machines, opts.json, &choice);
    }
    for message in &errors {
        eprintln!("instaade: {message}")
    }
    Ok(if errors.is_empty() { 0 } else { 1 })
}

fn last<'a>(pending: &BTreeMap<usize, &'a str>) -> Option<&'a str> {
    if pending.len() == 1 {
        pending.values().next().copied()
    } else {
        None
    }
}

fn print_data(
    mut identities: Vec<Value>,
    rows: Vec<Value>,
    machines: bool,
    json_out: bool,
    choice: &Selection,
) {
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
}
