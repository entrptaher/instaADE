mod desktop;
mod headless;
mod listing;
mod profiles;
mod sha256;
mod shared;
mod terminal;

use profiles::{Store, exit_status_code, is_self_bin, validate_name};
use std::env;
use std::ffi::{OsStr, OsString};
use std::io;
use std::process::Stdio;

const START: &str = "\
InstaADE  ·  accounts and machines

  instaade accounts               List sign-ins and workspaces
  instaade ls --all               Show machines across accounts
  instaade ls --all -i            Search machines and show an SSH command
  instaade --profile EMAIL ls     Use one desktop account
  instaade profile help           Manage profiles and defaults
  instaade headless help          Manage per-thread sandboxes
  instaade help                   Show the instabox command reference
";

const PROFILE_HELP: &str = "\
instaade — a thin CLI wrapper around instabox with named profiles and headless sandboxes

Accounts and workspaces:
  instaade accounts [--json]             all sign-ins and workspaces (* marks the CLI default)
  instaade ls --all [--org NAME] [--json]   machines across accounts (--all-profiles also works)
  instaade ls --all -i                   filter and select a machine to show its SSH command
  instaade ls --all --no-progress        hide the progress bar
  instaade --profile you@example.com ls     one running desktop account, by email
  instaade profile link work you@example.com  name a desktop account without signing in again
  instaade profile use <name|email>        choose a default for instaade
  instaade profile use @desktop             follow the account shown in the app
  instaade profile use @default             use your original instabox sign-in

Without a profile or desktop selection:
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
  default lookup. Switching accounts leaves sign-ins and SSH settings alone.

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
            validate_selector(&val)?;
            profile = Some(val);
            i += 2;
            continue;
        }
        if let Some(eq) = s.and_then(|s| s.strip_prefix("--profile=")) {
            if profile.is_some() {
                return Err("--profile given more than once".into());
            }
            validate_selector(eq)?;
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
        validate_selector(&name)?;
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
        if store.desktop.is_some() {
            return cmd
                .status()
                .map(|s| exit_status_code(&s))
                .unwrap_or_else(|e| {
                    eprintln!("instaade: could not run instabox: {e}");
                    127
                });
        }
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

fn run(mut args: Vec<OsString>) -> i32 {
    let store = Store::from_env();
    let shell = args.first().is_some_and(|a| a == "--as-instabox");
    if shell {
        args.remove(0);
    }
    let result = dispatch(store, args, shell);
    result.unwrap_or_else(|err| {
        eprintln!("instaade: {err}");
        2
    })
}

fn validate_selector(name: &str) -> Result<(), String> {
    if name
        .strip_prefix('@')
        .is_some_and(|n| validate_name(n).is_ok())
        || (name.contains('@')
            && name.len() <= 254
            && name.split('@').count() == 2
            && name.split('@').all(|s| !s.is_empty())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".@_+-".contains(&b)))
    {
        Ok(())
    } else {
        validate_name(name)
    }
}

fn dispatch(mut store: Store, args: Vec<OsString>, shell: bool) -> Result<i32, String> {
    if is_self_bin(&store.bin) {
        return Err("INSTAADE_INSTABOX_BIN points to instaade itself".into());
    }
    // Saved SSH commands always use the caller's own instabox login, even if the
    // desktop is closed or the follow preference cannot be read.
    if shell && args.first().is_some_and(|s| s == "ssh") {
        return Ok(exec_instabox(&store, None, &args));
    }
    let choice = shared::Selection::load(&store.base_dir).map_err(|e| e.to_string())?;
    if shell
        && (!choice.shell
            || [
                "INSTABOX_API_KEY",
                "XDG_CONFIG_HOME",
                "INSTABOX_SERVER",
                "INSTABOX_API",
                "INSTABOX_API_URL",
            ]
            .iter()
            .any(|k| env::var_os(k).is_some_and(|s| !s.is_empty())))
    {
        return Ok(exec_instabox(&store, None, &args));
    }
    let (explicit, rest) = extract_profile(args)?;
    if !shell && rest.is_empty() {
        // The npm launcher interprets an empty command as an install request.
        print!("{START}");
        return Ok(0);
    }
    let command = rest.first().and_then(|a| a.to_str()).unwrap_or("");
    if !shell {
        if command == "profile" {
            return Ok(run_profile_cmd(&store, &rest[1..]));
        }
        if command == "accounts" {
            return listing::list(&store, &rest[1..], false);
        }
        if matches!(command, "ls" | "list")
            && rest
                .iter()
                .skip(1)
                .take_while(|s| *s != "--")
                .any(|s| s == "--all" || s == "--all-profiles")
        {
            if explicit.is_some() && env::var_os("INSTAADE_PROFILE").is_none() {
                return Err("Choose either --all or --profile".into());
            }
            return listing::list(&store, &rest[1..], true);
        }
    }
    let override_server = rest
        .iter()
        .take_while(|s| *s != "--")
        .any(|s| s == "--server" || s.to_string_lossy().starts_with("--server="));
    if explicit.is_none()
        && (override_server
            || matches!(
                command,
                "update"
                    | "version"
                    | "help"
                    | "--help"
                    | "--version"
                    | "completion"
                    | "skills"
                    | ""
            ))
    {
        return Ok(exec_instabox(&store, None, &rest));
    }
    let mut profile = explicit.or_else(|| {
        if choice.follow || shell {
            Some("@desktop".into())
        } else {
            choice.profile
        }
    });
    if let Some(name) = profile.as_deref().filter(|n| !n.contains('@')) {
        let map = store.read_profiles()?;
        store.check_label(&map, name)?;
        if let Some(alias) = map.get(name).filter(|m| m.desktop) {
            let account = desktop::resolve(
                &store,
                alias.email.as_deref().ok_or("Invalid desktop alias")?,
            )?;
            if alias.user_id.as_deref() != Some(&account.user_id.to_string()) {
                return Err("This alias belongs to a different account.".into());
            }
            profile = Some(if account.login.contains('@') {
                account.login
            } else {
                format!("@{}", account.login)
            });
        }
    }
    if let Some(name) = profile.as_deref() {
        validate_selector(name)?;
        if name == "@default" {
            profile = None;
        } else if name.contains('@') {
            if override_server
                || matches!(
                    command,
                    "login" | "logout" | "sh" | "update" | "skills" | ""
                )
            {
                return Err("Use the desktop account menu for sign-in and sign-out, or choose a standalone CLI profile.".into());
            }
            let account = desktop::resolve(&store, name)?;
            store = desktop::connect(&store, &account)?;
            profile = Some(account.login);
        } else {
            store.check_path(name)?;
            if command == "login" {
                let mut login = vec![name.to_string()];
                login.extend(str_args(&rest[1..])?);
                return Ok(profile_login(&store, &login));
            }
        }
    }
    if command == "headless" && !shell {
        return Ok(headless::run(&store, profile.as_deref(), &rest[1..]));
    }
    Ok(exec_instabox(&store, profile.as_deref(), &rest))
}

fn profile_link(store: &Store, args: &[String]) -> Result<i32, String> {
    let [name, login] = args else {
        return Err("usage: instaade profile link <name> <email>".into());
    };
    validate_name(name)?;
    let account = desktop::resolve(store, login)?;
    store.update_profiles(|map| {
        store.check_label(map, name)?;
        if map.contains_key(name) || store.xdg_home(name).exists() {
            return Err(format!("{name} is already in use. Pick another name."));
        }
        map.insert(
            name.clone(),
            profiles::ProfileMeta {
                desktop: true,
                user_id: Some(account.user_id.to_string()),
                email: Some(account.login.clone()),
                created_at: profiles::now_secs(),
            },
        );
        Ok(())
    })?;
    println!("{name} uses {} while InstaADE is running", account.login);
    Ok(0)
}

fn profile_use(store: &Store, args: &[String]) -> Result<i32, String> {
    let [name] = args else {
        return Err("usage: instaade profile use <name|email|@default|@desktop>".into());
    };
    validate_selector(name)?;
    let mut choice = shared::Selection::load(&store.base_dir).map_err(|e| e.to_string())?;
    if name != "@default" {
        if name.contains('@') {
            desktop::resolve(store, name)?;
        } else if !store.read_profiles()?.contains_key(name) {
            return Err(format!("Unknown profile {name}"));
        }
    }
    choice.follow = name == "@desktop";
    if !choice.follow {
        choice.shell = false;
    }
    choice.profile = (!matches!(name.as_str(), "@default" | "@desktop")).then(|| name.clone());
    choice.save(&store.base_dir).map_err(|e| e.to_string())?;
    println!("instaade now uses {name}");
    Ok(0)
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
        "link" => profile_link(store, &args[1..]).unwrap_or_else(|e| {
            eprintln!("instaade: {e}");
            2
        }),
        "use" => profile_use(store, &args[1..]).unwrap_or_else(|e| {
            eprintln!("instaade: {e}");
            2
        }),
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
    let desktop = match desktop::accounts(store) {
        Ok(rows) => rows,
        Err(e) => {
            eprintln!("instaade: {e}");
            vec![]
        }
    };
    for (name, meta) in map.iter_mut() {
        if meta.desktop {
            let account = desktop
                .iter()
                .find(|a| Some(a.user_id.to_string()) == meta.user_id);
            rows.push(serde_json::json!({"name":name,"email":meta.email,"userId":meta.user_id,"signedIn":account.is_some_and(|a|a.signed_in),"desktop":true}));
            continue;
        }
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
    if refresh
        && let Err(e) = store.update_profiles(|latest| {
            for (name, value) in &map {
                if let Some(entry) = latest.get_mut(name)
                    && entry.created_at == value.created_at
                {
                    *entry = value.clone();
                }
            }
            Ok(())
        })
    {
        eprintln!("instaade: warning: {e}")
    }
    for a in desktop {
        let name = if a.login.contains('@') {
            a.login.clone()
        } else {
            format!("@{}", a.login)
        };
        rows.push(serde_json::json!({"name":name,"email":a.login,"userId":a.user_id.to_string(),"signedIn":a.signed_in,"desktop":true,"selected":a.selected}));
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
            "{:<26}  {:<30}  {:<12}  SOURCE",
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
            let source = if r["desktop"] == true {
                "desktop"
            } else {
                "CLI"
            };
            println!("{name:<26}  {email:<30}  {signed:<12}  {source}");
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
    if let Ok(profiles) = store.read_profiles()
        && let Some(alias) = profiles.get(&args[0]).filter(|p| p.desktop)
    {
        println!(
            "{}",
            store
                .base_dir
                .join("accounts")
                .join(alias.user_id.as_deref().unwrap_or_default())
                .display()
        );
        return 0;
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
    let removed = match store.update_profiles(|map| Ok(map.remove(name).is_some())) {
        Ok(removed) => removed,
        Err(e) => {
            eprintln!("instaade: {e}");
            return 1;
        }
    };
    if removed {
        println!(
            "removed profile '{name}' from profiles.json; its folder was left untouched: {}",
            store.xdg_home(name).display()
        );
    } else {
        println!("profile '{name}' is not in profiles.json (nothing changed on disk)");
    }
    0
}
