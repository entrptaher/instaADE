mod headless;
mod profiles;
mod sha256;

use profiles::{Store, exit_status_code, is_self_bin, validate_name};
use std::env;
use std::ffi::{OsStr, OsString};
use std::io;
use std::process::Stdio;

const PROFILE_HELP: &str = "\
instaade — a thin CLI wrapper around instabox with named profiles and headless sandboxes

Plain instabox, exactly as today:
  instaade <args...>                 runs `instabox <args...>` with your normal environment
                                     (~/.config/instabox or your own XDG_CONFIG_HOME,
                                     and INSTABOX_API_KEY if you set it)

With a named profile:
  instaade --profile <name> <args...>   runs `instabox <args...>` with XDG_CONFIG_HOME set to
                                        that profile's own folder under instaade's config
                                        (so its files live in <profile>/instabox/) and with
                                        INSTABOX_API_KEY unset so it cannot hide the sign-in.
  INSTAADE_PROFILE=<name> instaade ...  same as --profile <name> (--profile wins if both given).
  --profile is accepted before or after the instabox command, never after `--`.
  InstaADE never copies, moves or symlinks credentials.json between folders: each profile has
  one physical folder and instabox manages its sign-in and ssh/ keys there as usual.

Profile management (saved in <config>/profiles.json):
  instaade profile ls [--json] [--refresh]   list profiles; --refresh asks instabox whoami live
  instaade profile add <name>                create the profile entry and its folder
  instaade profile login <name> [flags...]    run `instabox login [flags...]` in that profile
                                            (flags like --no-browser or --provider github pass through)
  instaade profile path <name>               print the XDG_CONFIG_HOME for a profile name
  instaade profile rm <name>                 remove from profiles.json ONLY; the folder with
                                            credentials and ssh keys is left untouched
  instaade profile help                      show this help

Headless sandboxes (one per key/thread, runs on servers without a desktop):
  instaade [--profile <name>] headless help  show headless usage

Where files live:
  profiles.json and profile folders: $INSTAADE_CONFIG_HOME if set, else
  $XDG_CONFIG_HOME/instaade, else ~/.config/instaade.
  instaade only ever uses that tree and (when --profile is omitted) plain instabox's own
  default lookup. It never touches another application's config folder, never runs
  `instabox logout`, and never changes ~/.ssh/config.

Environment overrides:
  INSTAADE_CONFIG_HOME     folder for profiles.json, profiles/ and headless/ state
  INSTAADE_PROFILE         default profile name for instaade commands
  INSTAADE_INSTABOX_BIN    path or name of the instabox binary to run (default: instabox on PATH)

Exit codes: instabox commands exit with instabox's own exit code (or signal on Unix). Wrapper
usage errors exit 2, missing headless keys exit 4, wrapper I/O errors exit 1.
";

fn main() {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    let code = run(args);
    std::process::exit(code);
}

fn extract_profile(args: Vec<OsString>) -> Result<(Option<String>, Vec<OsString>), String> {
    let mut profile: Option<String> = None;
    let mut rest = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg.as_os_str() == OsStr::new("--") {
            rest.extend(args[i..].iter().cloned());
            break;
        }
        let s = arg.to_str();
        if s == Some("--profile") {
            if profile.is_some() {
                return Err("--profile given more than once".into());
            }
            let val = args
                .get(i + 1)
                .ok_or_else(|| "--profile needs a name".to_string())?
                .clone()
                .into_string()
                .map_err(|_| "profile name must be valid UTF-8".to_string())?;
            validate_name(&val)?;
            profile = Some(val);
            i += 2;
            continue;
        }
        if let Some(eq) = s.and_then(|s| s.strip_prefix("--profile=")) {
            if profile.is_some() {
                return Err("--profile given more than once".into());
            }
            validate_name(eq)?;
            profile = Some(eq.to_string());
            i += 1;
            continue;
        }
        rest.push(arg.clone());
        i += 1;
    }

    if profile.is_none()
        && let Some(env_profile) = env::var_os("INSTAADE_PROFILE").filter(|v| !v.is_empty())
    {
        let name = env_profile
            .into_string()
            .map_err(|_| "INSTAADE_PROFILE must be valid UTF-8".to_string())?;
        validate_name(&name)?;
        profile = Some(name);
    }
    Ok((profile, rest))
}

pub fn exec_instabox(store: &Store, profile: Option<&str>, args: &[OsString]) -> i32 {
    if is_self_bin(&store.bin) {
        eprintln!("instaade: INSTAADE_INSTABOX_BIN points to instaade itself");
        return 2;
    }
    let mut cmd = store.base_command(profile);
    cmd.args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        let code = if err.kind() == io::ErrorKind::NotFound {
            127
        } else {
            1
        };
        eprintln!("instaade: could not run instabox: {err}");
        code
    }
    #[cfg(not(unix))]
    {
        match cmd.status() {
            Ok(status) => exit_status_code(&status),
            Err(err) => {
                let code = if err.kind() == io::ErrorKind::NotFound {
                    127
                } else {
                    1
                };
                eprintln!("instaade: could not run instabox: {err}");
                code
            }
        }
    }
}

fn run(args: Vec<OsString>) -> i32 {
    let (profile, rest) = match extract_profile(args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("instaade: {e}");
            return 2;
        }
    };
    let store = Store::from_env();

    match rest.first().and_then(|s| s.to_str()) {
        Some("profile") => run_profile_cmd(&store, &rest[1..]),
        Some("headless") => headless::run(&store, profile.as_deref(), &rest[1..]),
        _ => exec_instabox(&store, profile.as_deref(), &rest),
    }
}

fn str_args(args: &[OsString]) -> Result<Vec<String>, String> {
    args.iter()
        .map(|a| {
            a.clone()
                .into_string()
                .map_err(|_| "profile arguments must be valid UTF-8".to_string())
        })
        .collect()
}

fn run_profile_cmd(store: &Store, raw: &[OsString]) -> i32 {
    let args = match str_args(raw) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("instaade: {e}");
            return 2;
        }
    };
    let Some(sub) = args.first().map(String::as_str) else {
        print!("{PROFILE_HELP}");
        return 0;
    };
    match sub {
        "help" | "--help" | "-h" => {
            print!("{PROFILE_HELP}");
            0
        }
        "ls" | "list" => profile_ls(store, &args[1..]),
        "add" => profile_add(store, &args[1..]),
        "login" => profile_login(store, &args[1..]),
        "path" => profile_path(store, &args[1..]),
        "rm" | "remove" => profile_rm(store, &args[1..]),
        other => {
            eprintln!("instaade: unknown profile command '{other}'\n\n{PROFILE_HELP}");
            2
        }
    }
}

fn profile_ls(store: &Store, args: &[String]) -> i32 {
    let mut json_out = false;
    let mut refresh = false;
    for a in args {
        match a.as_str() {
            "--json" => json_out = true,
            "--refresh" => refresh = true,
            other => {
                eprintln!("instaade: unknown flag '{other}' for profile ls");
                return 2;
            }
        }
    }
    let mut map = match store.read_profiles() {
        Ok(m) => m,
        Err(e) => {
            eprintln!("instaade: {e}");
            return 1;
        }
    };

    let mut rows = Vec::with_capacity(map.len());
    for (name, meta) in map.iter_mut() {
        if refresh && let Some(info) = store.whoami(Some(name)) {
            meta.email = info.email;
            meta.user_id = info.user_id;
        }
        rows.push(serde_json::json!({
            "name": name,
            "email": meta.email,
            "userId": meta.user_id,
            "signedIn": store.is_signed_in(name),
            "xdgHome": store.xdg_home(name).to_string_lossy(),
        }));
    }
    if refresh && let Err(e) = store.write_profiles(&map) {
        eprintln!("instaade: warning: could not save refreshed profile metadata: {e}");
    }

    if json_out {
        match serde_json::to_string_pretty(&rows) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("instaade: could not serialize profile list: {e}");
                return 1;
            }
        }
    } else if rows.is_empty() {
        println!("no profiles yet (add one with: instaade profile login <name>)");
    } else {
        println!(
            "{:<20}  {:<30}  {:<12}  XDG_CONFIG_HOME",
            "NAME", "EMAIL", "SIGNED IN"
        );
        for r in &rows {
            let name = r.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let email = r.get("email").and_then(|v| v.as_str()).unwrap_or("-");
            let signed = if r.get("signedIn").and_then(|v| v.as_bool()).unwrap_or(false) {
                "yes"
            } else {
                "no"
            };
            let xdg = r.get("xdgHome").and_then(|v| v.as_str()).unwrap_or("");
            println!("{name:<20}  {email:<30}  {signed:<12}  {xdg}");
        }
    }
    0
}

fn profile_add(store: &Store, args: &[String]) -> i32 {
    if args.len() != 1 {
        eprintln!("instaade: usage: instaade profile add <name>");
        return 2;
    }
    let name = &args[0];
    if let Err(e) = store.ensure_entry(name) {
        eprintln!("instaade: {e}");
        return 2;
    }
    println!(
        "profile '{name}' ready (XDG_CONFIG_HOME={})\nSign in with: instaade --profile {name} login",
        store.xdg_home(name).display()
    );
    0
}

fn profile_login(store: &Store, args: &[String]) -> i32 {
    let Some(name) = args.first() else {
        eprintln!("instaade: usage: instaade profile login <name> [login flags...]");
        return 2;
    };
    if let Err(e) = store.ensure_entry(name) {
        eprintln!("instaade: {e}");
        return 2;
    }
    if is_self_bin(&store.bin) {
        eprintln!("instaade: INSTAADE_INSTABOX_BIN points to instaade itself");
        return 2;
    }
    let mut cmd = store.base_command(Some(name));
    cmd.arg("login")
        .args(&args[1..])
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let status = match cmd.status() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("instaade: could not run instabox login: {e}");
            return 1;
        }
    };
    if !status.success() {
        return exit_status_code(&status);
    }
    if let Err(e) = store.record_whoami(name) {
        eprintln!("instaade: warning: could not save profile metadata: {e}");
    }
    0
}

fn profile_path(store: &Store, args: &[String]) -> i32 {
    if args.len() != 1 {
        eprintln!("instaade: usage: instaade profile path <name>");
        return 2;
    }
    if let Err(e) = validate_name(&args[0]) {
        eprintln!("instaade: {e}");
        return 2;
    }
    println!("{}", store.xdg_home(&args[0]).display());
    0
}

fn profile_rm(store: &Store, args: &[String]) -> i32 {
    if args.len() != 1 {
        eprintln!("instaade: usage: instaade profile rm <name>");
        return 2;
    }
    let name = &args[0];
    if let Err(e) = validate_name(name) {
        eprintln!("instaade: {e}");
        return 2;
    }
    let mut map = match store.read_profiles() {
        Ok(m) => m,
        Err(e) => {
            eprintln!("instaade: {e}");
            return 1;
        }
    };
    if map.remove(name).is_some() {
        if let Err(e) = store.write_profiles(&map) {
            eprintln!("instaade: {e}");
            return 1;
        }
        println!(
            "removed profile '{name}' from profiles.json; its folder was left untouched: {}",
            store.xdg_home(name).display()
        );
    } else {
        println!("profile '{name}' is not in profiles.json (nothing changed on disk)");
    }
    0
}
