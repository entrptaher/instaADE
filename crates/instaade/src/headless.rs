use crate::profiles::{
    Store, create_private_dir, exit_status_code, now_secs, output_with_timeout, write_json_atomic,
};
use crate::sha256::hex_digest;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

const DIRTY_CHECK_SCRIPT: &str = include_str!("check-work.sh");

const HELP: &str = "\
instaade headless — one persistent sandbox per key (thread, chat or session), no desktop needed

Usage:
  instaade [--profile NAME] headless up KEY [--template T | --snapshot S] [--org ORG]
                                     [--vcpus N --mem-mib M] [--auto-suspend D] [--no-resume] [--json]
  instaade [--profile NAME] headless ls [--json]
  instaade [--profile NAME] headless status KEY [--json]
  instaade [--profile NAME] headless exec KEY [instabox exec flags] -- <command...>
  instaade [--profile NAME] headless ssh KEY [-- ssh args or command]
  instaade [--profile NAME] headless pause KEY       (aliases: suspend, down — suspends, never deletes)
  instaade [--profile NAME] headless resume KEY      (aliases: wake)
  instaade [--profile NAME] headless rm KEY --yes [--force]

How it works:
  - KEY is any label you choose (for example a chat or thread id). One KEY in one profile
    maps to at most one managed sandbox, tagged at create time with metadata
    instaade-headless=1 and instaade-key=<hash of profile and KEY>.
  - `up` looks up that tag with `instabox ls --meta ...` before creating anything, and holds a
    per-key file lock. Recovery requires a matching account and allocation record.
    An uncertain result blocks another create. It resumes a suspended sandbox and
    starts a stopped one unless --no-resume is given.
  - Plain `--profile` works exactly like elsewhere in instaade: that profile's own XDG home
    is used and INSTABOX_API_KEY is ignored. Without --profile, your normal instabox
    environment (~/.config/instabox or your XDG_CONFIG_HOME) is used unchanged.
  - `down`/`pause` only suspend. `rm` needs --yes, refuses to delete a sandbox whose home has
    uncommitted git changes or unpushed commits (or cannot be checked because it is not running or unreachable),
    and only deletes anyway with --force. Ledger lives under instaade's config folder.
";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    key: String,
    #[serde(default)]
    user: String,
    #[serde(default)]
    allocation: String,
    #[serde(default)]
    org: Option<String>,
    #[serde(default)]
    machine_id: Option<String>,
    #[serde(default)]
    machine_name: Option<String>,
    #[serde(default)]
    state_hint: String,
    created_at: u64,
    updated_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Ledger {
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, Entry>,
}

struct Machine {
    id: String,
    name: String,
    state: String,
    org_id: Option<String>,
    value: Value,
}

impl Machine {
    fn from_value(v: Value) -> Option<Self> {
        let id = v.get("id")?.as_str()?.to_string();
        let name = v
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or(&id)
            .to_string();
        let state = v
            .get("state")
            .and_then(|s| s.as_str())
            .unwrap_or("unknown")
            .to_string();
        let org_id = v.get("orgId").and_then(|o| o.as_str()).map(str::to_string);
        Some(Self {
            id,
            name,
            state,
            org_id,
            value: v,
        })
    }

    fn meta_str(&self, key: &str) -> Option<&str> {
        self.value.get("metadata")?.get(key)?.as_str()
    }
}

fn ledger_dir(store: &Store) -> PathBuf {
    store.base_dir.join("headless")
}

fn ledger_path(store: &Store) -> PathBuf {
    ledger_dir(store).join("allocations.json")
}

fn read_ledger(store: &Store) -> Result<BTreeMap<String, Entry>, String> {
    let path = ledger_path(store);
    let data = match fs::read(&path) {
        Ok(d) => d,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(format!("could not read {}: {e}", path.display())),
    };
    let ledger: Ledger = serde_json::from_slice(&data)
        .map_err(|e| format!("{} is not valid JSON: {e}", path.display()))?;
    Ok(ledger.entries)
}

fn update_ledger<T>(
    store: &Store,
    f: impl FnOnce(&mut BTreeMap<String, Entry>) -> T,
) -> Result<T, String> {
    create_private_dir(&ledger_dir(store))
        .map_err(|e| format!("could not create ledger dir: {e}"))?;
    let _guard = crate::profiles::lock(&ledger_dir(store).join("ledger.lock"))
        .map_err(|e| format!("could not lock ledger: {e}"))?;
    let mut entries = read_ledger(store)?;
    let out = f(&mut entries);
    let ledger = Ledger {
        version: 1,
        entries,
    };
    write_json_atomic(&ledger_path(store), &ledger)
        .map_err(|e| format!("could not write ledger: {e}"))?;
    Ok(out)
}

fn key_hash(profile: Option<&str>, key: &str) -> String {
    let material = format!("{}\0{}", profile.unwrap_or(""), key);
    hex_digest(material.as_bytes())[..16].to_string()
}

fn list_headless_machines(
    store: &Store,
    profile: Option<&str>,
) -> Result<Vec<Machine>, (i32, String)> {
    let mut cmd = store.base_command(profile);
    cmd.args(["ls", "--meta", "instaade-headless=1", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = output_with_timeout(&mut cmd, Duration::from_secs(60))
        .map_err(|e| (1, format!("instaade: could not list sandboxes: {e}\n")))?;
    if !out.status.success() {
        return Err((
            exit_status_code(&out.status),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ));
    }
    let values: Vec<Value> = serde_json::from_slice(&out.stdout).map_err(|e| {
        (
            1,
            format!("instaade: instabox ls --json returned invalid JSON: {e}\n"),
        )
    })?;
    let mut machines: Vec<Machine> = values
        .into_iter()
        .filter(|v| {
            v.get("metadata")
                .and_then(|m| m.get("instaade-key"))
                .and_then(|k| k.as_str())
                .is_some()
        })
        .filter_map(Machine::from_value)
        .collect();
    machines.sort_by(|a, b| {
        let ca = a
            .value
            .get("createdAt")
            .and_then(|c| c.as_str())
            .unwrap_or("");
        let cb = b
            .value
            .get("createdAt")
            .and_then(|c| c.as_str())
            .unwrap_or("");
        ca.cmp(cb).then_with(|| a.id.cmp(&b.id))
    });
    Ok(machines)
}

fn invalid(message: impl std::fmt::Display) -> (i32, String) {
    (1, format!("instaade: {message}\n"))
}

fn owner(store: &Store, profile: Option<&str>) -> Result<String, (i32, String)> {
    store
        .desktop
        .as_ref()
        .map(|s| s.user.to_string())
        .or_else(|| store.whoami(profile)?.user_id)
        .ok_or_else(|| invalid("Cannot verify the signed-in user. Check instabox whoami."))
}

// Labels let us recover an interrupted create. A label alone never authorizes
// adopting a machine from another installation or a different account.
fn find_machine(
    store: &Store,
    profile: Option<&str>,
    hash: &str,
) -> Result<Option<Machine>, (i32, String)> {
    let ledger = read_ledger(store).map_err(invalid)?;
    let entry = ledger.get(hash);
    if let Some(e) = entry
        && e.user != owner(store, profile)?
    {
        return Err(invalid(
            "The saved sandbox belongs to a different or unverified account.",
        ));
    }
    let mut candidates = list_headless_machines(store, profile)?
        .into_iter()
        .filter(|m| m.meta_str("instaade-key") == Some(hash));
    let found = candidates.next();
    if candidates.next().is_some() {
        return Err(invalid(
            "Multiple machines share this key. Refusing to pick one.",
        ));
    }
    let Some(e) = entry else {
        if found.is_some() {
            return Err(invalid("A matching tag has no local ownership record."));
        }
        return Ok(None);
    };
    let Some(m) = found.or_else(|| get_machine(store, profile, e.machine_id.as_deref()?)) else {
        return Err(invalid(
            "The previous creation or lookup is unresolved. Retry after the machine is visible. No new machine was requested.",
        ));
    };
    if e.allocation.is_empty()
        || m.meta_str("instaade-allocation") != Some(e.allocation.as_str())
        || m.meta_str("instaade-headless") != Some("1")
        || m.meta_str("instaade-key") != Some(hash)
        || e.machine_id.as_ref().is_some_and(|id| id != &m.id)
        || m.org_id.is_none()
        || e.org
            .as_ref()
            .is_some_and(|org| m.org_id.as_ref() != Some(org))
    {
        return Err(invalid(
            "Sandbox ID, ownership or workspace mismatch. No action taken.",
        ));
    }
    if e.machine_id.is_none() || e.org.is_none() {
        update_ledger(store, |entries| {
            if let Some(next) = entries.get_mut(hash)
                && next.allocation == e.allocation
            {
                next.machine_id = Some(m.id.clone());
                next.org = m.org_id.clone();
            }
        })
        .map_err(invalid)?;
    }
    Ok(Some(m))
}

fn check_setup(machine: &Machine) -> Result<(), (i32, String)> {
    if let Some(status) = machine.meta_str("setupStatus")
        && !matches!(status, "succeeded" | "success")
    {
        return Err(invalid(format!(
            "Setup for {} is {status}. Inspect the machine before continuing.",
            machine.name
        )));
    }
    Ok(())
}

fn get_machine(store: &Store, profile: Option<&str>, id: &str) -> Option<Machine> {
    let mut cmd = store.base_command(profile);
    cmd.args(["get", id, "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let out = output_with_timeout(&mut cmd, Duration::from_secs(30)).ok()?;
    if !out.status.success() {
        return None;
    }
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    Machine::from_value(v)
}

fn fail(code: i32, msg: &str) -> i32 {
    eprintln!("{msg}");
    code
}

fn power_action(
    store: &Store,
    profile: Option<&str>,
    m: &Machine,
    action: &str,
) -> Result<(), (i32, String)> {
    let mut cmd = store.base_command(profile);
    cmd.args([action, m.id.as_str()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = output_with_timeout(&mut cmd, Duration::from_secs(180))
        .map_err(|e| (1, format!("instaade: {action} failed: {e}\n")))?;
    if out.status.success() {
        Ok(())
    } else {
        Err((
            exit_status_code(&out.status),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }
}

fn ensure_running(
    store: &Store,
    profile: Option<&str>,
    m: Machine,
) -> Result<Machine, (i32, String)> {
    match m.state.as_str() {
        "suspended" => {
            power_action(store, profile, &m, "resume")?;
        }
        "stopped" => {
            power_action(store, profile, &m, "start")?;
        }
        _ => return Ok(m),
    }
    Ok(get_machine(store, profile, &m.id).unwrap_or(m))
}

fn take_opt(args: &[String], i: &mut usize, name: &str) -> Result<Option<String>, String> {
    let arg = &args[*i];
    if arg == name {
        let val = args
            .get(*i + 1)
            .ok_or_else(|| format!("{name} needs a value"))?
            .clone();
        *i += 2;
        return Ok(Some(val));
    }
    let prefix = format!("{name}=");
    if let Some(rest) = arg.strip_prefix(&prefix) {
        *i += 1;
        return Ok(Some(rest.to_string()));
    }
    Ok(None)
}

fn arg_strings(args: &[OsString]) -> Result<Vec<String>, String> {
    args.iter()
        .map(|a| {
            a.clone()
                .into_string()
                .map_err(|_| "arguments to this subcommand must be UTF-8".to_string())
        })
        .collect()
}

type CreateFlags = (String, Vec<String>, Option<String>, bool, bool);

fn parse_create_flags(args: &[String]) -> Result<CreateFlags, String> {
    let mut key: Option<String> = None;
    let mut create_args: Vec<String> = Vec::new();
    let mut org: Option<String> = None;
    let mut resume = true;
    let mut json_out = false;

    let value_flags = [
        "--template",
        "--snapshot",
        "--vcpus",
        "--mem-mib",
        "--auto-suspend",
        "--ready-timeout",
        "--setup-file",
    ];
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--no-resume" {
            resume = false;
            i += 1;
            continue;
        }
        if a == "--json" {
            json_out = true;
            i += 1;
            continue;
        }
        if a == "--org" || a.starts_with("--org=") {
            let v = take_opt(args, &mut i, "--org")?.unwrap_or_default();
            if v.is_empty() {
                return Err("--org needs a value".into());
            }
            org = Some(v);
            continue;
        }
        let mut matched = false;
        for flag in value_flags {
            if a == flag || a.starts_with(&format!("{flag}=")) {
                let v = take_opt(args, &mut i, flag)?.unwrap_or_default();
                if v.is_empty() {
                    return Err(format!("{flag} needs a value"));
                }
                create_args.push(flag.to_string());
                create_args.push(v);
                matched = true;
                break;
            }
        }
        if matched {
            continue;
        }
        if a.starts_with('-') {
            return Err(format!(
                "unsupported flag '{a}' for headless up (managed sandboxes own --name and --meta)"
            ));
        }
        if key.is_some() {
            return Err(format!("unexpected extra argument '{a}'"));
        }
        if a.is_empty() || a.len() > 200 {
            return Err("KEY must be 1-200 characters".into());
        }
        key = Some(a.clone());
        i += 1;
    }
    let key = key.ok_or_else(|| "headless up needs a KEY".to_string())?;
    Ok((key, create_args, org, resume, json_out))
}

pub fn run(store: &Store, profile: Option<&str>, args: &[OsString]) -> i32 {
    let args = match arg_strings(args) {
        Ok(a) => a,
        Err(e) => return fail(2, &format!("instaade: {e}")),
    };
    let Some(sub) = args.first().map(String::as_str) else {
        print!("{HELP}");
        return 0;
    };
    match sub {
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            0
        }
        "up" => cmd_up(store, profile, &args[1..]),
        "ls" | "list" => cmd_ls(store, profile, &args[1..]),
        "status" => cmd_status(store, profile, &args[1..]),
        "exec" => cmd_exec(store, profile, &args[1..]),
        "ssh" => cmd_ssh(store, profile, &args[1..]),
        "pause" | "suspend" | "down" => cmd_simple_power(store, profile, &args[1..], false),
        "resume" | "wake" => cmd_simple_power(store, profile, &args[1..], true),
        "rm" => cmd_rm(store, profile, &args[1..]),
        other => fail(
            2,
            &format!("instaade: unknown headless command '{other}'\n\n{HELP}"),
        ),
    }
}

fn allocate(
    store: &Store,
    profile: Option<&str>,
    key: &str,
    hash: &str,
    args: &[String],
    org: Option<&str>,
) -> Result<(Machine, bool), (i32, String)> {
    let mut org_id = org.map(str::to_owned);
    if let Some(name) = org
        && !name.starts_with("org_")
    {
        let data = crate::desktop::query(store, profile, &["workspace", "ls"]).map_err(invalid)?;
        let mut ids = data
            .get("orgs")
            .unwrap_or(&data)
            .as_array()
            .into_iter()
            .flatten()
            .filter(|o| o["id"] == name || o["name"] == name)
            .filter_map(|o| o["id"].as_str());
        let Some(one) = ids.next() else {
            return Err(invalid("Unknown workspace"));
        };
        if ids.next().is_some() {
            return Err(invalid("Ambiguous workspace. Use an organization ID."));
        }
        org_id = Some(one.to_owned());
    }
    if let Some(m) = find_machine(store, profile, hash)? {
        if org_id.is_some() && m.org_id != org_id {
            return Err(invalid(
                "This key is already assigned to a different workspace.",
            ));
        }
        return Ok((m, false));
    }
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(invalid)?;
    let allocation = format!("{:032x}", u128::from_le_bytes(nonce));
    let now = now_secs();
    let entry = Entry {
        key: key.into(),
        org: org_id.clone(),
        machine_id: None,
        machine_name: None,
        user: owner(store, profile)?,
        allocation: allocation.clone(),
        state_hint: "creating".into(),
        created_at: now,
        updated_at: now,
    };
    update_ledger(store, |map| map.insert(hash.into(), entry)).map_err(invalid)?;
    let mut cmd = store.base_command(profile);
    cmd.args([
        "create",
        "--name",
        &format!("ib-kl-{hash}"),
        "--meta",
        "instaade-headless=1",
        "--meta",
        &format!("instaade-key={hash}"),
        "--meta",
        &format!("instaade-allocation={allocation}"),
    ]);
    if let Some(org) = org_id {
        cmd.args(["--org", &org]);
    }
    cmd.args(args)
        .arg("--json")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = output_with_timeout(&mut cmd, Duration::from_secs(900)).map_err(invalid)?;
    let value: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let id = value["id"].as_str().or_else(|| value["machineId"].as_str());
    if let Some(id) = id {
        update_ledger(store, |map| {
            if let Some(entry) = map.get_mut(hash) {
                entry.machine_id = Some(id.into())
            }
        })
        .map_err(invalid)?;
    }
    if !out.status.success() {
        let code = exit_status_code(&out.status);
        if id.is_none()
            && matches!(code, 2 | 3 | 5)
            && (value["error"]["code"].is_string() || (code == 5 && out.stdout.is_empty()))
        {
            update_ledger(store, |map| map.remove(hash)).map_err(invalid)?;
        }
        return Err((code, String::from_utf8_lossy(&out.stderr).into_owned()));
    }
    let m = find_machine(store, profile, hash)?
        .ok_or_else(|| invalid("Machine creation not yet confirmed"))?;
    Ok((m, true))
}

fn cmd_up(store: &Store, profile: Option<&str>, raw: &[String]) -> i32 {
    let (key, create_args, org, resume, json_out) = match parse_create_flags(raw) {
        Ok(v) => v,
        Err(e) => return fail(2, &format!("instaade: {e}")),
    };
    let hash = key_hash(profile, &key);
    let lock_path = ledger_dir(store).join("locks").join(format!("{hash}.lock"));
    let _guard = match crate::profiles::lock(&lock_path) {
        Ok(f) => f,
        Err(e) => return fail(1, &e.to_string()),
    };
    let (mut machine, created) =
        match allocate(store, profile, &key, &hash, &create_args, org.as_deref()) {
            Ok(v) => v,
            Err((code, err)) => return fail(code, err.trim()),
        };
    if let Err((code, err)) = check_setup(&machine) {
        return fail(code, err.trim());
    }
    if resume {
        machine = match ensure_running(store, profile, machine) {
            Ok(m) => m,
            Err((code, err)) => return fail(code, err.trim()),
        };
        if machine.state != "running" {
            return fail(1, "instaade: sandbox is not running yet");
        }
    }
    if let Err(e) = update_ledger(store, |map| {
        if let Some(e) = map.get_mut(&hash) {
            e.machine_name = Some(machine.name.clone());
            e.state_hint = machine.state.clone();
            e.updated_at = now_secs();
        }
    }) {
        return fail(1, &e);
    }
    let org = &machine.org_id;

    if json_out {
        println!(
            "{}",
            json!({
                "key": key,
                "hash": hash,
                "profile": profile,
                "org": org,
                "id": machine.id,
                "name": machine.name,
                "state": machine.state,
                "orgId": machine.org_id,
                "created": created,
            })
        );
    } else {
        println!(
            "{}\t{}\t{}\t{}",
            machine.name,
            machine.id,
            machine.state,
            if created { "created" } else { "existing" }
        );
    }
    0
}

fn cmd_ls(store: &Store, profile: Option<&str>, raw: &[String]) -> i32 {
    let mut json_out = false;
    for a in raw {
        match a.as_str() {
            "--json" => json_out = true,
            _ => return fail(2, &format!("instaade: unknown flag '{a}' for headless ls")),
        }
    }
    let machines = match list_headless_machines(store, profile) {
        Ok(m) => m,
        Err((code, err)) => {
            eprint!("{err}");
            return code;
        }
    };
    let entries = match read_ledger(store) {
        Ok(rows) => rows,
        Err(e) => return fail(1, &e),
    };
    let user = match owner(store, profile) {
        Ok(u) => u,
        Err((code, e)) => return fail(code, e.trim()),
    };
    let rows: Vec<Value> = machines
        .iter()
        .filter(|m| {
            m.meta_str("instaade-key")
                .and_then(|h| entries.get(h))
                .is_some_and(|e| {
                    e.user == user
                        && key_hash(profile, &e.key)
                            == m.meta_str("instaade-key").unwrap_or_default()
                        && m.meta_str("instaade-allocation") == Some(&e.allocation)
                        && e.machine_id.as_ref() == Some(&m.id)
                })
        })
        .map(|m| {
            let h = m.meta_str("instaade-key").unwrap_or("");
            let key = entries.get(h).map(|e| e.key.as_str()).unwrap_or(h);
            json!({
                "key": key,
                "hash": h,
                "profile": profile,
                "id": m.id,
                "name": m.name,
                "state": m.state,
                "orgId": m.org_id,
            })
        })
        .collect();
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).unwrap_or_else(|_| "[]".into())
        );
    } else if rows.is_empty() {
        println!("no headless sandboxes");
    } else {
        println!("KEY\tNAME\tSTATE\tID");
        for r in &rows {
            println!(
                "{}\t{}\t{}\t{}",
                r.get("key").and_then(|v| v.as_str()).unwrap_or(""),
                r.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                r.get("state").and_then(|v| v.as_str()).unwrap_or(""),
                r.get("id").and_then(|v| v.as_str()).unwrap_or("")
            );
        }
    }
    0
}

fn parse_key_json(raw: &[String], cmd: &str) -> Result<(String, bool), String> {
    let mut key: Option<String> = None;
    let mut json_out = false;
    for a in raw {
        match a.as_str() {
            "--json" => json_out = true,
            s if s.starts_with('-') => return Err(format!("unknown flag '{s}' for {cmd}")),
            s => {
                if key.is_some() {
                    return Err(format!("unexpected extra argument '{s}'"));
                }
                key = Some(s.to_string());
            }
        }
    }
    Ok((key.ok_or_else(|| format!("{cmd} needs a KEY"))?, json_out))
}

fn resolve_for_key(
    store: &Store,
    profile: Option<&str>,
    key: &str,
) -> Result<(String, Machine), i32> {
    let hash = key_hash(profile, key);
    match find_machine(store, profile, &hash) {
        Ok(Some(m)) => {
            check_setup(&m).map_err(|(code, err)| fail(code, err.trim()))?;
            Ok((hash, m))
        }
        Ok(None) => Err(fail(
            4,
            &format!(
                "instaade: no headless sandbox for '{key}' in this profile/org; create one with 'instaade headless up {key}'"
            ),
        )),
        Err((code, err)) => {
            eprint!("{err}");
            Err(code)
        }
    }
}

fn cmd_status(store: &Store, profile: Option<&str>, raw: &[String]) -> i32 {
    let (key, json_out) = match parse_key_json(raw, "headless status") {
        Ok(v) => v,
        Err(e) => return fail(2, &format!("instaade: {e}")),
    };
    let (hash, m) = match resolve_for_key(store, profile, &key) {
        Ok(v) => v,
        Err(c) => return c,
    };
    if json_out {
        println!(
            "{}",
            json!({
                "key": key,
                "hash": hash,
                "profile": profile,
                "id": m.id,
                "name": m.name,
                "state": m.state,
                "orgId": m.org_id,
            })
        );
    } else {
        println!("{}\t{}\t{}\t{}", key, m.name, m.id, m.state);
    }
    0
}

fn cmd_exec(store: &Store, profile: Option<&str>, raw: &[String]) -> i32 {
    let Some(key) = raw.first() else {
        return fail(
            2,
            "instaade: usage: instaade headless exec KEY [exec flags] -- <command...>",
        );
    };
    if key.starts_with('-') {
        return fail(2, "instaade: KEY must come first in headless exec");
    }
    let rest = &raw[1..];
    let dash = rest.iter().position(|a| a == "--");
    let Some(dash_idx) = dash else {
        return fail(
            2,
            "instaade: put '--' before the command: instaade headless exec KEY -- <command...>",
        );
    };
    let before = &rest[..dash_idx];
    let after = &rest[dash_idx + 1..];
    if after.is_empty() {
        return fail(2, "instaade: no command given after '--'");
    }
    let mut no_wake = false;
    let mut exec_flags: Vec<String> = Vec::new();
    for a in before {
        if a == "--no-wake" {
            no_wake = true;
        } else {
            exec_flags.push(a.clone());
        }
    }

    let (_, m) = match resolve_for_key(store, profile, key) {
        Ok(v) => v,
        Err(c) => return c,
    };
    if !no_wake
        && m.state == "suspended"
        && let Err((code, err)) = power_action(store, profile, &m, "resume")
    {
        eprint!("{err}");
        return code;
    }

    let mut pass: Vec<OsString> = vec!["exec".into(), m.id.clone().into()];
    pass.extend(exec_flags.into_iter().map(OsString::from));
    pass.push("--".into());
    pass.extend(after.iter().map(OsString::from));
    crate::exec_instabox(store, profile, &pass)
}

fn cmd_ssh(store: &Store, profile: Option<&str>, raw: &[String]) -> i32 {
    let Some(key) = raw.first() else {
        return fail(
            2,
            "instaade: usage: instaade headless ssh KEY [-- ssh args]",
        );
    };
    let (_, m) = match resolve_for_key(store, profile, key) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let mut pass: Vec<OsString> = vec!["ssh".into(), m.id.clone().into()];
    pass.extend(raw[1..].iter().map(OsString::from));
    crate::exec_instabox(store, profile, &pass)
}

fn cmd_simple_power(store: &Store, profile: Option<&str>, raw: &[String], up: bool) -> i32 {
    let (key, _) = match parse_key_json(raw, "headless power") {
        Ok(v) => v,
        Err(e) => return fail(2, &format!("instaade: {e}")),
    };
    let (_, m) = match resolve_for_key(store, profile, &key) {
        Ok(v) => v,
        Err(c) => return c,
    };
    if up {
        match m.state.as_str() {
            "suspended" => crate::exec_instabox(store, profile, &["resume".into(), m.id.into()]),
            "stopped" => crate::exec_instabox(store, profile, &["start".into(), m.id.into()]),
            _ => {
                println!("{}\t{}\t{}", m.name, m.id, m.state);
                0
            }
        }
    } else if m.state == "suspended" {
        println!("{}\t{}\tsuspended", m.name, m.id);
        0
    } else {
        crate::exec_instabox(store, profile, &["suspend".into(), m.id.into()])
    }
}

fn cmd_rm(store: &Store, profile: Option<&str>, raw: &[String]) -> i32 {
    let mut key: Option<String> = None;
    let mut yes = false;
    let mut force = false;
    for a in raw {
        match a.as_str() {
            "--yes" | "-y" => yes = true,
            "--force" => force = true,
            s if s.starts_with('-') => {
                return fail(2, &format!("instaade: unknown flag '{s}' for headless rm"));
            }
            s => {
                if key.is_some() {
                    return fail(2, &format!("instaade: unexpected extra argument '{s}'"));
                }
                key = Some(s.to_string());
            }
        }
    }
    let Some(key) = key else {
        return fail(2, "instaade: headless rm needs a KEY");
    };
    if !yes {
        return fail(
            2,
            &format!(
                "instaade: pass --yes to delete '{key}' (add --force to skip the uncommitted-work check)"
            ),
        );
    }

    let hash = key_hash(profile, &key);
    let lock_path = ledger_dir(store).join("locks").join(format!("{hash}.lock"));
    let _guard = match crate::profiles::lock(&lock_path) {
        Ok(f) => f,
        Err(e) => return fail(1, &format!("instaade: could not lock key: {e}")),
    };

    let found = match find_machine(store, profile, &hash) {
        Ok(m) => m,
        Err((code, err)) => {
            eprint!("{err}");
            return code;
        }
    };
    let Some(m) = found else {
        let _ = update_ledger(store, |map| {
            map.remove(&hash);
        });
        println!("no sandbox for '{key}' (nothing to delete)");
        return 0;
    };

    if !force {
        if m.state != "running" {
            return fail(
                1,
                &format!(
                    "instaade: refusing to delete '{}': it is '{}', not running, so uncommitted work cannot be checked. Resume it first, or pass --force to delete anyway.",
                    m.name, m.state
                ),
            );
        }
        let mut cmd = store.base_command(profile);
        cmd.args(["exec", m.id.as_str(), "--", DIRTY_CHECK_SCRIPT])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        match output_with_timeout(&mut cmd, Duration::from_secs(60)) {
            Ok(out) if out.status.success() && out.stdout == b"instaade-checked-clean\n" => {}
            Ok(out) => {
                let _ = io::Write::write_all(&mut io::stdout(), &out.stdout);
                let _ = io::Write::write_all(&mut io::stderr(), &out.stderr);
                return fail(
                    1,
                    &format!(
                        "instaade: refusing to delete '{}': uncommitted changes (or check failed). Commit/push them, or pass --force to delete anyway.",
                        m.name
                    ),
                );
            }
            Err(e) => {
                return fail(
                    1,
                    &format!(
                        "instaade: refusing to delete '{}': could not check for uncommitted work ({e}). Pass --force to delete anyway.",
                        m.name
                    ),
                );
            }
        }
    }

    // Re-check ownership and revision after the potentially slow work scan.
    match find_machine(store, profile, &hash) {
        Ok(Some(current))
            if current.id == m.id
                && current.value["revision"] == m.value["revision"]
                && current.state == m.state => {}
        _ => return fail(1, "instaade: sandbox changed during deletion checks"),
    }
    // exec() would discard the process, its lock and all cleanup on Unix.
    let status = store
        .base_command(profile)
        .args(["rm", &m.id, "--yes"])
        .status();
    let code = match status {
        Ok(s) => exit_status_code(&s),
        Err(e) => return fail(1, &e.to_string()),
    };
    if code == 0
        && let Err(e) = update_ledger(store, |map| map.remove(&hash))
    {
        return fail(1, &e);
    }
    code
}
