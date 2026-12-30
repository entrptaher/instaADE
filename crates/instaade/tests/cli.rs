use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

const FAKE_PYTHON: &str = r#"#!/usr/bin/env python3
import json, os, sys, uuid
from pathlib import Path

argv = sys.argv[1:]
xdg = os.environ.get("XDG_CONFIG_HOME")
if not xdg:
    xdg = str(Path.home() / ".config")
cfg = Path(xdg) / "instabox"
cfg.mkdir(parents=True, exist_ok=True)

log_path = os.environ.get("FAKE_LOG")
if log_path:
    with open(log_path, "a") as f:
        f.write(json.dumps({
            "argv": argv,
            "xdg": os.environ.get("XDG_CONFIG_HOME"),
            "api_key": os.environ.get("INSTABOX_API_KEY"),
            "instaade_profile": os.environ.get("INSTAADE_PROFILE"),
        }) + "\n")

def machines_path():
    return Path(xdg) / "fake-machines.json"

def load_machines():
    p = machines_path()
    return json.loads(p.read_text()) if p.exists() else []

def save_machines(ms):
    machines_path().write_text(json.dumps(ms))

api_key = os.environ.get("INSTABOX_API_KEY")
cmd = argv[0] if argv else ""

if cmd == "logout":
    sys.exit(99)

if cmd == "whoami":
    if api_key:
        print(json.dumps({"userId": 999, "email": "apikey@example.test"}))
        sys.exit(0)
    cred = cfg / "credentials.json"
    if not cred.exists() and os.environ.get("FAKE_USER"):
        print(json.dumps({"userId":int(os.environ["FAKE_USER"]), "login":"fake@example.test"}))
        sys.exit(0)
    if not cred.exists():
        sys.exit(3)
    data = json.loads(cred.read_text())
    print(json.dumps({"userId": data.get("userId", 1), "email": data.get("email", "")}))
    sys.exit(0)

if cmd == "login":
    if os.environ.get("FAKE_LOGIN_FAIL") == "1":
        print("fake login failed", file=sys.stderr)
        sys.exit(1)
    user_id = int(os.environ.get("FAKE_LOGIN_USER", "123"))
    email = os.environ.get("FAKE_LOGIN_EMAIL", "user@example.test")
    (cfg / "credentials.json").write_text(json.dumps({"userId": user_id, "email": email}))
    ssh = cfg / "ssh"
    ssh.mkdir(exist_ok=True)
    (ssh / "id_ed25519").write_text("KEY-" + str(user_id))
    (cfg / "workspace.json").write_text(json.dumps({"defaults": {}}))
    print("logged in")
    sys.exit(0)

if cmd == "ls":
    if os.environ.get("WAIT_FOR_FIRST_ROW") and Path(xdg).name == "slow":
        import time
        until = time.monotonic() + 6
        while not Path(os.environ["WAIT_FOR_FIRST_ROW"]).exists():
            if time.monotonic() > until:
                sys.exit(9)
            time.sleep(.02)
    metas = []
    i = 1
    while i < len(argv):
        a = argv[i]
        if a == "--meta" and i + 1 < len(argv):
            k, _, v = argv[i + 1].partition("=")
            metas.append((k, v))
            i += 2
            continue
        if a.startswith("--meta="):
            k, _, v = a[len("--meta="):].partition("=")
            metas.append((k, v))
        i += 1
    ms = load_machines()
    ms = [m for m in ms if all(m.get("metadata", {}).get(k) == v for k, v in metas)]
    print(json.dumps(ms))
    sys.exit(int(os.environ.get("FAKE_EXIT_CODE", "0")))

if cmd == "create":
    opts = {}
    metas = {}
    i = 1
    while i < len(argv):
        a = argv[i]
        if a == "--meta" and i + 1 < len(argv):
            k, _, v = argv[i + 1].partition("=")
            metas[k] = v
            i += 2
            continue
        if a.startswith("--") and a != "--json":
            if i + 1 < len(argv) and not argv[i + 1].startswith("--"):
                opts[a] = argv[i + 1]
                i += 2
            else:
                i += 1
            continue
        i += 1
    if os.environ.get("FAKE_CREATE_FAIL") == "1":
        print("quota exceeded", file=sys.stderr)
        sys.exit(5)
    ms = load_machines()
    count = len(ms) + 1
    m = {
        "id": f"sb-{uuid.uuid4().hex[:8]}",
        "name": opts.get("--name", f"box-{count}"),
        "state": "running",
        "orgId": opts.get("--org", "org_default"),
        "metadata": metas,
        "createdAt": f"2026-12-29T00:00:{count:02d}Z",
        "createArgv": argv,
    }
    ms.append(m)
    save_machines(ms)
    if os.environ.get("FAKE_CREATE_CRASH_AFTER") == "1":
        print("connection lost after create", file=sys.stderr)
        sys.exit(75)
    print(json.dumps(m))
    sys.exit(0)

if cmd in ("resume", "start", "suspend"):
    if len(argv) < 2:
        sys.exit(2)
    if cmd == "resume" and os.environ.get("FAKE_RESUME_FAIL") == "1":
        print("cannot resume right now", file=sys.stderr)
        sys.exit(1)
    mid = argv[1]
    ms = load_machines()
    found = False
    for m in ms:
        if m["id"] == mid or m["name"] == mid:
            found = True
            m["state"] = "suspended" if cmd == "suspend" else "running"
    save_machines(ms)
    if not found:
        sys.exit(4)
    print(cmd + " ok")
    sys.exit(0)

if cmd == "get":
    mid = argv[1]
    for m in load_machines():
        if m["id"] == mid or m["name"] == mid:
            print(json.dumps(m))
            sys.exit(0)
    sys.exit(4)

if cmd == "exec":
    mid = argv[1]
    ms = load_machines()
    m = next((x for x in ms if x["id"] == mid or x["name"] == mid), None)
    state = m["state"] if m is not None else "running"
    cmd_args = argv[argv.index("--") + 1:] if "--" in argv else []
    joined = " ".join(cmd_args)
    if "uncommitted changes in" in joined and "git -C" in joined:
        if os.environ.get("FAKE_DIRTY") == "1":
            print("uncommitted changes in /data/shop")
            sys.exit(1)
        if os.environ.get("FAKE_EXEC_UNREACHABLE") == "1":
            print("sandbox unreachable", file=sys.stderr)
            sys.exit(1)
        print("instaade-checked-clean")
        sys.exit(0)
    if os.environ.get("FAKE_EXEC_UNREACHABLE") == "1":
        print("sandbox unreachable", file=sys.stderr)
        sys.exit(1)
    print(json.dumps({"execArgs": argv, "state": state}))
    sys.exit(int(os.environ.get("FAKE_EXEC_EXIT", "0")))

if cmd == "ssh":
    print("ssh " + " ".join(argv[1:]))
    sys.exit(int(os.environ.get("FAKE_SSH_EXIT", "0")))

if cmd == "rm":
    mid = argv[1]
    save_machines([m for m in load_machines() if m["id"] != mid and m["name"] != mid])
    print("deleted")
    sys.exit(0)

print(json.dumps({
    "cmd": argv,
    "xdg": os.environ.get("XDG_CONFIG_HOME"),
    "api_key": os.environ.get("INSTABOX_API_KEY"),
}))
sys.exit(int(os.environ.get("FAKE_EXIT_CODE", "0")))
"#;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("instaade-cli-test-{}-{}", std::process::id(), n));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct Rig {
    _tmp: TempDir,
    home: PathBuf,
    default_xdg: PathBuf,
    config_home: PathBuf,
    bin: PathBuf,
    log: PathBuf,
}

impl Rig {
    fn new() -> Self {
        let tmp = TempDir::new();
        let home = tmp.path.join("home");
        let default_xdg = home.join(".config");
        let config_home = default_xdg.join("instaade");
        fs::create_dir_all(&default_xdg).unwrap();
        let bin = tmp.path.join("fake-instabox");
        fs::write(&bin, FAKE_PYTHON).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let log = tmp.path.join("calls.jsonl");
        Self {
            _tmp: tmp,
            home,
            default_xdg,
            config_home,
            bin,
            log,
        }
    }

    fn cmd(&self, args: &[&str], envs: &[(&str, &str)]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_instaade"));
        c.args(args)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.default_xdg)
            .env("INSTAADE_CONFIG_HOME", &self.config_home)
            .env("INSTAADE_INSTABOX_BIN", &self.bin)
            .env("FAKE_LOG", &self.log)
            .env_remove("INSTAADE_PROFILE")
            .env_remove("INSTABOX_API_KEY")
            .env_remove("FAKE_CREATE_FAIL")
            .env_remove("FAKE_CREATE_CRASH_AFTER")
            .env_remove("FAKE_DIRTY")
            .env_remove("FAKE_EXEC_UNREACHABLE")
            .env_remove("FAKE_EXEC_EXIT")
            .env_remove("FAKE_LOGIN_FAIL");
        if args.contains(&"headless") {
            c.env("FAKE_USER", "42");
        }
        for (k, v) in envs {
            c.env(k, v);
        }
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args, &[]).output().unwrap()
    }

    fn run_env(&self, args: &[&str], envs: &[(&str, &str)]) -> Output {
        self.cmd(args, envs).output().unwrap()
    }

    fn entries(&self) -> Vec<Value> {
        let Ok(data) = fs::read_to_string(&self.log) else {
            return Vec::new();
        };
        data.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn clear_log(&self) {
        let _ = fs::remove_file(&self.log);
    }

    fn log_for(&self, first: &str) -> Vec<Value> {
        self.entries()
            .into_iter()
            .filter(|e| {
                e.get("argv")
                    .and_then(|a| a.get(0))
                    .and_then(|v| v.as_str())
                    == Some(first)
            })
            .collect()
    }

    fn profile_xdg(&self, name: &str) -> PathBuf {
        self.config_home.join("profiles").join(name)
    }

    fn machines(&self, xdg: &Path) -> Vec<Value> {
        let p = xdg.join("fake-machines.json");
        if !p.exists() {
            return Vec::new();
        }
        serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap()
    }

    fn machines_in(&self, profile: Option<&str>) -> Vec<Value> {
        let xdg = profile
            .map(|p| self.profile_xdg(p))
            .unwrap_or_else(|| self.default_xdg.clone());
        self.machines(&xdg)
    }
}

fn ok(out: &Output) {
    assert!(
        out.status.success(),
        "expected success, got {:?}\nstdout: {}\nstderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn json_out(out: &Output) -> Value {
    serde_json::from_str(&stdout(out)).unwrap_or_else(|e| {
        panic!(
            "not JSON: {e}\nstdout: {}\nstderr: {}",
            stdout(out),
            stderr(out)
        )
    })
}

#[test]
fn no_command_is_local_help_and_never_starts_the_instabox_installer() {
    let r = Rig::new();
    for args in [&[][..], &["--profile", "personal"][..]] {
        let result = r.run(args);
        ok(&result);
        assert!(stdout(&result).contains("instaade ls --all -i"));
    }
    assert!(r.entries().is_empty());
}

#[test]
fn scripted_listings_are_quiet_and_never_wait_for_a_key() {
    let r = Rig::new();
    for args in [&["ls", "--all", "--json"][..], &["accounts", "--json"]] {
        let result = r.run(args);
        ok(&result);
        assert!(result.stderr.is_empty());
        assert_eq!(json_out(&result), serde_json::json!([]));
    }
    let plain = r.run(&["ls", "--all"]);
    ok(&plain);
    assert!(stdout(&plain).starts_with("ACCOUNT"));
    assert!(plain.stderr.is_empty());
    assert!(!plain.stdout.contains(&27));
    assert_eq!(code(&r.run(&["ls", "--all", "--interactive"])), 2);
    assert_eq!(code(&r.run(&["ls", "--all", "-i", "--json"])), 2);
}

#[cfg(unix)]
#[test]
fn terminal_shows_progress_then_each_account_and_lets_me_filter_without_connecting() {
    let r = Rig::new();
    for (profile, id) in [("fast", "1"), ("slow", "2")] {
        ok(&r.run_env(
            &["profile", "login", profile],
            &[
                ("FAKE_LOGIN_USER", id),
                ("FAKE_LOGIN_EMAIL", &format!("{profile}@example.test")),
            ],
        ));
        let machine = serde_json::json!([{"id":format!("m_{id}"),"name":format!("dev-{profile}"),"state":"running","orgId":"engineering"}]);
        fs::write(
            r.profile_xdg(profile).join("fake-machines.json"),
            serde_json::to_vec(&machine).unwrap(),
        )
        .unwrap();
    }
    let base = r.cmd(&[], &[]);
    let mut cmd = Command::new("python3");
    for (key, value) in base.get_envs() {
        if let Some(v) = value {
            cmd.env(key, v);
        } else {
            cmd.env_remove(key);
        }
    }
    let result = cmd
        .arg("-c")
        .arg(include_str!("terminal.py"))
        .arg(base.get_program())
        .output()
        .unwrap();
    ok(&result);
    assert!(r.log_for("ssh").is_empty());
}

#[test]
fn plain_passthrough_keeps_args_env_and_exit_code() {
    let r = Rig::new();
    let out = r.run_env(
        &["ls", "--json", "--server", "https://example.test"],
        &[("INSTABOX_API_KEY", "ibk_secret"), ("FAKE_EXIT_CODE", "7")],
    );
    assert_eq!(code(&out), 7);
    let entries = r.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0]["argv"],
        serde_json::json!(["ls", "--json", "--server", "https://example.test"])
    );
    assert_eq!(
        entries[0]["xdg"],
        Value::String(r.default_xdg.to_string_lossy().into_owned())
    );
    assert_eq!(entries[0]["api_key"], "ibk_secret");

    // help and --help also pass straight through to instabox
    r.clear_log();
    ok(&r.run(&["help"]));
    ok(&r.run(&["--help"]));
    let helps = r.entries();
    assert_eq!(helps[0]["argv"], serde_json::json!(["help"]));
    assert_eq!(helps[1]["argv"], serde_json::json!(["--help"]));
}

#[test]
fn following_both_commands_never_retargets_native_ssh() {
    let r = Rig::new();
    fs::create_dir_all(&r.config_home).unwrap();
    fs::write(
        r.config_home.join("selection.json"),
        r#"{"follow":true,"shell":true}"#,
    )
    .unwrap();
    let out = r
        .cmd(&["--as-instabox", "ssh", "dev-1", "--", "hostname"], &[])
        .env_remove("XDG_CONFIG_HOME")
        .env("INSTAADE_PROFILE", "other")
        .output()
        .unwrap();
    ok(&out);
    let call = &r.entries()[0];
    assert_eq!(
        call["argv"],
        serde_json::json!(["ssh", "dev-1", "--", "hostname"])
    );
    assert!(call["xdg"].is_null() || call["xdg"] == "");
}

#[test]
fn profile_flag_maps_xdg_and_hides_api_key() {
    let r = Rig::new();
    for args in [
        &["--profile", "work", "ls", "--json"][..],
        &["ls", "--profile", "work", "--json"][..],
        &["--profile=work", "ls", "--json"][..],
    ] {
        let out = r.run_env(args, &[("INSTABOX_API_KEY", "ibk_secret")]);
        ok(&out);
    }
    let expected_xdg = r.profile_xdg("work").to_string_lossy().into_owned();
    for e in r.entries() {
        assert_eq!(e["argv"], serde_json::json!(["ls", "--json"]));
        assert_eq!(e["xdg"], Value::String(expected_xdg.clone()));
        assert_eq!(e["api_key"], Value::Null);
    }

    // Unsigned profiles must return instabox's auth-required exit code (3), NOT use INSTABOX_API_KEY.
    r.clear_log();
    assert_eq!(
        code(&r.run_env(
            &["whoami"],
            &[
                ("INSTAADE_PROFILE", "work"),
                ("INSTABOX_API_KEY", "ibk_secret"),
            ],
        )),
        3
    );
    assert_eq!(
        code(&r.run_env(
            &["--profile", "other", "whoami"],
            &[("INSTABOX_API_KEY", "ibk_secret")]
        )),
        3
    );
    let entries = r.entries();
    assert_eq!(entries[0]["xdg"], Value::String(expected_xdg));
    assert_eq!(
        entries[1]["xdg"],
        Value::String(r.profile_xdg("other").to_string_lossy().into_owned())
    );
}

#[test]
fn double_dash_stops_profile_parsing() {
    let r = Rig::new();
    ok(&r.run(&[
        "--profile",
        "work",
        "exec",
        "box",
        "--",
        "echo",
        "--profile",
        "prod",
    ]));
    ok(&r.run(&["exec", "box", "--", "--profile"]));
    let entries = r.entries();
    assert_eq!(
        entries[0]["argv"],
        serde_json::json!(["exec", "box", "--", "echo", "--profile", "prod"])
    );
    assert_eq!(
        entries[0]["xdg"],
        Value::String(r.profile_xdg("work").to_string_lossy().into_owned())
    );
    assert_eq!(
        entries[1]["argv"],
        serde_json::json!(["exec", "box", "--", "--profile"])
    );
    assert_eq!(
        entries[1]["xdg"],
        Value::String(r.default_xdg.to_string_lossy().into_owned())
    );
}

#[test]
fn bad_profile_names_fail_before_spawning_instabox() {
    let r = Rig::new();
    for name in ["../evil", "a/b", ".hidden", "-x", "", "a b"] {
        let out = r.run(&["--profile", name, "ls"]);
        assert_eq!(code(&out), 2, "name {name:?} should fail: {}", stdout(&out));
    }
    assert_eq!(code(&r.run(&["--profile"])), 2);
    assert_eq!(code(&r.run(&["--profile", "a", "--profile", "b", "ls"])), 2);
    assert!(r.entries().is_empty(), "instabox must not run on bad flags");
    assert!(!r.config_home.join("profiles").exists());
}

#[test]
fn profile_login_ls_rm_never_delete_or_logout_or_touch_default() {
    let r = Rig::new();
    // A pre-existing default ~/.config/instabox sign-in (taher's real layout analogue).
    let default_ib = r.default_xdg.join("instabox");
    fs::create_dir_all(&default_ib).unwrap();
    fs::write(
        default_ib.join("credentials.json"),
        "{\"userId\":777,\"email\":\"default@example.test\"}",
    )
    .unwrap();
    fs::create_dir_all(default_ib.join("ssh")).unwrap();
    fs::write(default_ib.join("ssh/id_ed25519"), "DEFAULT-KEY").unwrap();

    ok(&r.run_env(
        &["profile", "login", "personal"],
        &[
            ("FAKE_LOGIN_USER", "42"),
            ("FAKE_LOGIN_EMAIL", "me@example.test"),
        ],
    ));
    ok(&r.run_env(
        &[
            "profile",
            "login",
            "work",
            "--no-browser",
            "--provider",
            "github",
        ],
        &[
            ("FAKE_LOGIN_USER", "43"),
            ("FAKE_LOGIN_EMAIL", "work@example.test"),
        ],
    ));

    let p_creds = r.profile_xdg("personal").join("instabox/credentials.json");
    let w_creds = r.profile_xdg("work").join("instabox/credentials.json");
    assert!(
        fs::symlink_metadata(&p_creds)
            .unwrap()
            .file_type()
            .is_file()
    );
    assert!(
        fs::symlink_metadata(&w_creds)
            .unwrap()
            .file_type()
            .is_file()
    );
    assert_ne!(fs::read(&p_creds).unwrap(), fs::read(&w_creds).unwrap());

    let ls = json_out(&r.run(&["profile", "ls", "--json"]));
    let arr = ls.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["name"], "personal");
    assert_eq!(arr[0]["email"], "me@example.test");
    assert_eq!(arr[0]["signedIn"], true);
    assert_eq!(arr[1]["name"], "work");
    assert_eq!(arr[1]["email"], "work@example.test");

    let path_out = r.run(&["profile", "path", "work"]);
    assert_eq!(
        stdout(&path_out).trim(),
        r.profile_xdg("work").to_string_lossy()
    );

    // rm only removes from profiles.json; files on disk survive.
    ok(&r.run(&["profile", "rm", "work"]));
    assert!(!r.profiles_file_has("work"));
    assert!(w_creds.exists(), "credentials.json must survive profile rm");
    assert!(
        r.profile_xdg("work")
            .join("instabox/ssh/id_ed25519")
            .exists(),
        "ssh keys must survive profile rm"
    );

    // work still reachable by direct XDG home, personal still reachable via --profile
    let direct = Command::new(&r.bin)
        .args(["whoami"])
        .env("XDG_CONFIG_HOME", r.profile_xdg("work"))
        .output()
        .unwrap();
    ok(&direct);
    let via_profile = r.run(&["--profile", "personal", "whoami"]);
    ok(&via_profile);
    assert_eq!(json_out(&via_profile)["userId"], 42);

    // Default ~/.config/instabox was never moved, replaced, or rewritten.
    assert!(
        fs::symlink_metadata(default_ib.join("credentials.json"))
            .unwrap()
            .file_type()
            .is_file()
    );
    assert_eq!(
        fs::read_to_string(default_ib.join("credentials.json")).unwrap(),
        "{\"userId\":777,\"email\":\"default@example.test\"}"
    );
    assert_eq!(
        fs::read_to_string(default_ib.join("ssh/id_ed25519")).unwrap(),
        "DEFAULT-KEY"
    );

    let logins: Vec<Value> = r
        .log_for("login")
        .into_iter()
        .filter(|e| e["argv"].as_array().map(|a| a.len()).unwrap_or(0) > 1)
        .collect();
    assert_eq!(logins.len(), 1);
    assert_eq!(
        logins[0]["argv"],
        serde_json::json!(["login", "--no-browser", "--provider", "github"])
    );
    assert!(r.log_for("logout").is_empty(), "never run instabox logout");
}

impl Rig {
    fn profiles_file_has(&self, name: &str) -> bool {
        let data: Value = serde_json::from_str(
            &fs::read_to_string(self.config_home.join("profiles.json")).unwrap(),
        )
        .unwrap();
        data["profiles"].get(name).is_some()
    }
}

#[test]
fn failed_login_keeps_old_credentials_and_exit_code() {
    let r = Rig::new();
    ok(&r.run_env(
        &["profile", "login", "personal"],
        &[("FAKE_LOGIN_USER", "42"), ("FAKE_LOGIN_EMAIL", "a@b.test")],
    ));
    let cred_path = r.profile_xdg("personal").join("instabox/credentials.json");
    let before = fs::read(&cred_path).unwrap();

    let out = r.run_env(
        &["profile", "login", "personal"],
        &[("FAKE_LOGIN_FAIL", "1")],
    );
    assert_eq!(code(&out), 1);
    assert_eq!(fs::read(&cred_path).unwrap(), before);
    assert!(r.log_for("logout").is_empty());
}

#[test]
fn headless_up_is_idempotent_and_scoped_per_profile() {
    let r = Rig::new();
    let a1 = json_out(&r.run(&[
        "--profile",
        "work",
        "headless",
        "up",
        "chat-1",
        "--template",
        "t3os",
        "--auto-suspend",
        "30m",
        "--json",
    ]));
    ok(&r.run(&[
        "--profile",
        "work",
        "headless",
        "up",
        "chat-1",
        "--template",
        "t3os",
        "--json",
    ]));
    let a1_again = json_out(&r.run(&["--profile", "work", "headless", "up", "chat-1", "--json"]));
    assert_eq!(a1["created"], true);
    assert_eq!(a1["state"], "running");
    assert_eq!(a1_again["created"], false);
    assert_eq!(a1["id"], a1_again["id"]);

    ok(&r.run(&["--profile", "work", "headless", "up", "chat-2"]));
    let other_profile = r.run(&["--profile", "personal", "headless", "up", "chat-1"]);
    ok(&other_profile);

    assert_eq!(r.machines_in(Some("work")).len(), 2);
    assert_eq!(r.machines_in(Some("personal")).len(), 1);
    assert_eq!(r.machines_in(None).len(), 0);
    assert_eq!(r.log_for("create").len(), 3);

    let work_ms = r.machines_in(Some("work"));
    for m in &work_ms {
        assert_eq!(m["metadata"]["instaade-headless"], "1");
        assert!(m["metadata"]["instaade-key"].as_str().unwrap().len() == 16);
    }
    let argv = work_ms[0]["createArgv"].as_array().unwrap();
    assert!(argv.contains(&Value::String("--template".into())));
    assert!(argv.contains(&Value::String("t3os".into())));
    assert_eq!(
        work_ms[0]["metadata"]["instaade-key"],
        Value::String(key_hash_of(&a1))
    );
}

fn key_hash_of(up_json: &Value) -> String {
    up_json["hash"].as_str().unwrap().to_string()
}

#[test]
fn headless_crash_after_create_adopts_machine_instead_of_duplicating() {
    let r = Rig::new();
    let crashed = r.run_env(
        &["--profile", "work", "headless", "up", "t1", "--json"],
        &[("FAKE_CREATE_CRASH_AFTER", "1")],
    );
    assert_eq!(code(&crashed), 75);
    assert_eq!(r.machines_in(Some("work")).len(), 1);
    let mid = r.machines_in(Some("work"))[0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Ledger recorded intent before calling create.
    let ledger: Value = serde_json::from_str(
        &fs::read_to_string(r.config_home.join("headless/allocations.json")).unwrap(),
    )
    .unwrap();
    assert!(ledger["entries"].as_object().unwrap().len() == 1);

    // Retry after the crash: must adopt the tagged machine, NOT create another.
    let out = r.run(&["--profile", "work", "headless", "up", "t1", "--json"]);
    ok(&out);
    let v = json_out(&out);
    assert_eq!(v["created"], false);
    assert_eq!(v["id"], Value::String(mid));
    assert_eq!(r.machines_in(Some("work")).len(), 1);
    assert_eq!(r.log_for("create").len(), 1, "must never double-create");

    // Concurrent-style repeat after failed create (no machine created) is clean too.
    let fail = r.run_env(
        &["--profile", "work", "headless", "up", "t2"],
        &[("FAKE_CREATE_FAIL", "1")],
    );
    assert_eq!(code(&fail), 5);
    ok(&r.run(&["--profile", "work", "headless", "up", "t2"]));
    assert_eq!(r.machines_in(Some("work")).len(), 2);
}

#[test]
fn headless_lifecycle_exec_ssh_and_wake_behavior() {
    let r = Rig::new();
    ok(&r.run(&["--profile", "work", "headless", "up", "t1"]));

    // pause suspends, never deletes
    ok(&r.run(&["--profile", "work", "headless", "pause", "t1"]));
    let st = json_out(&r.run(&["--profile", "work", "headless", "status", "t1", "--json"]));
    assert_eq!(st["state"], "suspended");
    assert_eq!(r.machines_in(Some("work")).len(), 1);

    // exec auto-resumes suspended machine and forwards exit code and '--' args
    let ex = r.run_env(
        &[
            "--profile",
            "work",
            "headless",
            "exec",
            "t1",
            "--json",
            "--",
            "echo",
            "hi there",
        ],
        &[("FAKE_EXEC_EXIT", "23")],
    );
    assert_eq!(code(&ex), 23, "stderr: {}", stderr(&ex));
    let v = json_out(&ex);
    assert_eq!(v["state"], "running");
    let exec_argv: Vec<&str> = v["execArgs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect();
    assert_eq!(exec_argv.last().copied(), Some("hi there"));
    assert!(
        exec_argv
            .windows(2)
            .any(|w| w == ["echo", "hi there"] || w.contains(&"--"))
    );

    // --no-wake leaves suspended machine asleep during exec
    ok(&r.run(&["--profile", "work", "headless", "pause", "t1"]));
    ok(&r.run(&[
        "--profile",
        "work",
        "headless",
        "exec",
        "t1",
        "--no-wake",
        "--",
        "true",
    ]));
    assert_eq!(
        json_out(&r.run(&["--profile", "work", "headless", "status", "t1", "--json"]))["state"],
        "suspended"
    );

    // resume wakes it
    ok(&r.run(&["--profile", "work", "headless", "resume", "t1"]));
    assert_eq!(r.machines_in(Some("work"))[0]["state"], "running");

    // ssh invokes instabox ssh with machine id and profile XDG
    r.clear_log();
    let ssh = r.run(&[
        "--profile",
        "work",
        "headless",
        "ssh",
        "t1",
        "--",
        "ls",
        "-la",
    ]);
    ok(&ssh);
    assert!(stdout(&ssh).contains("-- ls -la"));
    let ssh_logs = r.log_for("ssh");
    assert_eq!(ssh_logs.len(), 1);
    assert_eq!(
        ssh_logs[0]["xdg"],
        Value::String(r.profile_xdg("work").to_string_lossy().into_owned())
    );

    // missing key exits 4 and does not create anything
    let missing = r.run(&[
        "--profile",
        "work",
        "headless",
        "exec",
        "nope",
        "--",
        "true",
    ]);
    assert_eq!(code(&missing), 4);
}

#[test]
fn headless_rm_guards_unsaved_work_and_requires_yes() {
    let r = Rig::new();
    ok(&r.run(&["--profile", "work", "headless", "up", "t1"]));

    // without --yes: refused, exit 2
    let no_yes = r.run(&["--profile", "work", "headless", "rm", "t1"]);
    assert_eq!(code(&no_yes), 2);
    assert_eq!(r.machines_in(Some("work")).len(), 1);

    // dirty working tree: refused even with --yes
    let dirty = r.run_env(
        &["--profile", "work", "headless", "rm", "t1", "--yes"],
        &[("FAKE_DIRTY", "1")],
    );
    assert_eq!(code(&dirty), 1);
    assert!(stdout(&dirty).contains("uncommitted changes"));
    assert_eq!(r.machines_in(Some("work")).len(), 1);
    assert_eq!(r.log_for("rm").len(), 0, "instabox rm must not run");

    // unreachable sandbox: refused (cannot verify clean)
    let unreachable = r.run_env(
        &["--profile", "work", "headless", "rm", "t1", "--yes"],
        &[("FAKE_EXEC_UNREACHABLE", "1")],
    );
    assert_eq!(code(&unreachable), 1);
    assert_eq!(r.machines_in(Some("work")).len(), 1);

    // suspended (not running, cannot check): refused
    ok(&r.run(&["--profile", "work", "headless", "down", "t1"]));
    let suspended = r.run(&["--profile", "work", "headless", "rm", "t1", "--yes"]);
    assert_eq!(code(&suspended), 1);
    assert_eq!(r.machines_in(Some("work")).len(), 1);

    // clean running sandbox: deleted
    ok(&r.run(&["--profile", "work", "headless", "resume", "t1"]));
    ok(&r.run(&["--profile", "work", "headless", "rm", "t1", "--yes"]));
    assert_eq!(r.machines_in(Some("work")).len(), 0);

    // already gone: idempotent exit 0
    ok(&r.run(&["--profile", "work", "headless", "rm", "t1", "--yes"]));

    // --force deletes even when dirty
    ok(&r.run(&["--profile", "work", "headless", "up", "t2"]));
    ok(&r.run_env(
        &[
            "--profile",
            "work",
            "headless",
            "rm",
            "t2",
            "--yes",
            "--force",
        ],
        &[("FAKE_DIRTY", "1")],
    ));
    assert_eq!(r.machines_in(Some("work")).len(), 0);
}

#[test]
fn self_bin_guard_blocks_recursion() {
    let r = Rig::new();
    let self_exe = env!("CARGO_BIN_EXE_instaade");
    let out = r.run_env(&["ls"], &[("INSTAADE_INSTABOX_BIN", self_exe)]);
    assert_eq!(code(&out), 2);
    assert!(stderr(&out).contains("itself"));
}

#[test]
fn profiles_register_both_login_forms_and_reject_case_collisions() {
    let r = Rig::new();
    ok(&r.run_env(
        &["--profile", "work", "login"],
        &[("FAKE_LOGIN_USER", "42")],
    ));
    assert!(r.profiles_file_has("work"));
    assert_eq!(code(&r.run(&["profile", "login", "Work"])), 2);
    assert_eq!(code(&r.run(&["--profile", "WORK", "login"])), 2);
    assert_eq!(
        json_out(&r.run(&["--profile", "work", "whoami"]))["userId"],
        42
    );
    ok(&r.run_env(
        &["profile", "login", "personal"],
        &[("FAKE_LOGIN_USER", "46")],
    ));
    ok(&r.run(&["profile", "use", "work"]));
    assert_eq!(json_out(&r.run(&["whoami"]))["userId"], 42);
    assert_eq!(
        json_out(&r.run(&["--profile", "personal", "whoami"]))["userId"],
        46
    );
    assert_eq!(
        json_out(&r.run(&["accounts", "--json"]))
            .as_array()
            .unwrap()
            .len(),
        2
    );
    ok(&r.run(&["profile", "use", "@default"]));
    assert_eq!(code(&r.run(&["whoami"])), 3);
    assert_ne!(
        code(&r.run(&["--profile", "missing@example.test", "ls"])),
        0
    );
}

#[test]
fn concurrent_profile_adds_keep_every_entry() {
    let r = Rig::new();
    let children: Vec<_> = (0..12)
        .map(|i| {
            r.cmd(&["profile", "add", &format!("p{i}")], &[])
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut c in children {
        assert!(c.wait().unwrap().success())
    }
    assert_eq!(
        json_out(&r.run(&["profile", "ls", "--json"]))
            .as_array()
            .unwrap()
            .len(),
        12
    );
}

#[test]
fn all_profiles_reports_the_account_for_each_machine_and_honors_workspace() {
    let r = Rig::new();
    for (name, id, email, org) in [
        ("work", "42", "w@example.test", "org_team"),
        ("personal", "21", "p@example.test", "org_home"),
    ] {
        ok(&r.run_env(
            &["profile", "login", name],
            &[("FAKE_LOGIN_USER", id), ("FAKE_LOGIN_EMAIL", email)],
        ));
        let up = r.run(&[
            "--profile",
            name,
            "headless",
            "up",
            "chat",
            "--org",
            org,
            "--json",
        ]);
        ok(&up);
        assert_eq!(json_out(&up)["orgId"], org);
    }
    let all = json_out(&r.run(&["ls", "--all", "--json"]));
    assert_eq!(all.as_array().unwrap().len(), 2);
    let filtered = json_out(&r.run(&["ls", "--all-profiles", "--org", "org_team", "--json"]));
    assert_eq!(filtered.as_array().unwrap().len(), 1);
    assert_eq!(filtered[0]["account"], "w@example.test");
    assert_ne!(
        code(&r.run(&[
            "--profile",
            "work",
            "headless",
            "up",
            "chat",
            "--org",
            "org_other"
        ])),
        0
    );
    assert_eq!(r.log_for("create").len(), 2);
}

#[test]
fn uncertain_create_and_duplicate_or_reassigned_machines_never_trigger_another_action() {
    let r = Rig::new();
    let up = ["headless", "up", "chat"];
    assert_eq!(
        code(&r.run_env(&up, &[("FAKE_CREATE_CRASH_AFTER", "1")])),
        75
    );
    let path = r.default_xdg.join("fake-machines.json");
    let mut ms = r.machines_in(None);
    fs::write(&path, "[]").unwrap();
    assert_ne!(code(&r.run(&up)), 0);
    assert_eq!(r.log_for("create").len(), 1);
    fs::write(&path, serde_json::to_vec(&ms).unwrap()).unwrap();
    ok(&r.run(&up));
    assert_ne!(code(&r.run_env(&up, &[("FAKE_USER", "777")])), 0);
    let mut clone = ms[0].clone();
    clone["id"] = "another-id".into();
    ms.push(clone);
    fs::write(&path, serde_json::to_vec(&ms).unwrap()).unwrap();
    assert_ne!(code(&r.run(&["headless", "exec", "chat", "--", "pwd"])), 0);
    assert_ne!(
        code(&r.run(&["headless", "rm", "chat", "--yes", "--force"])),
        0
    );
    assert!(r.log_for("exec").is_empty() && r.log_for("rm").is_empty());
    ms.pop();
    ms[0]["metadata"]["setupStatus"] = "failed".into();
    fs::write(&path, serde_json::to_vec(&ms).unwrap()).unwrap();
    assert_ne!(code(&r.run(&up)), 0);
    ok(&r.run(&["headless", "rm", "chat", "--yes", "--force"]));
    let ledger: Value =
        serde_json::from_slice(&fs::read(r.config_home.join("headless/allocations.json")).unwrap())
            .unwrap();
    assert!(ledger["entries"].as_object().unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn real_deletion_check_blocks_nested_worktrees_git_errors_and_unpushed_commits() {
    let r = Rig::new();
    let work = r.home.join("deep/repo/inside/the/home");
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .env("HOME", &r.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&r.home)
            .output()
            .unwrap();
        ok(&out);
    };
    let check = || {
        Command::new("/bin/bash")
            .args([
                "-c",
                &include_str!("../src/check-work.sh").replace("/data", "$HOME"),
            ])
            .env("HOME", &r.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&r.home)
            .output()
            .unwrap()
    };
    let path = work.to_str().unwrap();
    git(&["init", "-q", path]);
    ok(&check());
    fs::write(work.join("newfile"), "unsaved").unwrap();
    assert_ne!(code(&check()), 0);
    git(&["-C", path, "add", "."]);
    git(&[
        "-C",
        path,
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.test",
        "commit",
        "-qm",
        "unpublished",
    ]);
    assert_ne!(code(&check()), 0);
    git(&["-C", path, "update-ref", "refs/remotes/test/main", "HEAD"]);
    ok(&check());
    let linked = r.home.join("linked");
    git(&[
        "-C",
        path,
        "worktree",
        "add",
        "--detach",
        linked.to_str().unwrap(),
    ]);
    fs::write(linked.join("notes"), "work").unwrap();
    assert_ne!(code(&check()), 0);
    fs::remove_file(linked.join("notes")).unwrap();
    ok(&check());
    fs::write(work.join(".git/index"), "broken").unwrap();
    assert_ne!(code(&check()), 0);
}

#[cfg(unix)]
#[test]
fn unavailable_desktop_account_falls_back_to_its_duplicate_native_sign_in() {
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    let r = Rig::new();
    let dir = tempfile::tempdir().unwrap();
    let socket = UnixListener::bind(dir.path().join("desktop.sock")).unwrap();
    let serve = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut s, _) = socket.accept().unwrap();
            let mut req = String::new();
            use std::io::BufRead;
            std::io::BufReader::new(&mut s).read_line(&mut req).unwrap();
            let accounts = serde_json::json!({"Accounts":[{"userId":42,"login":"alex@example.test","signedIn":false,"selected":true,"orgs":{}}]});
            writeln!(s, "{accounts}").unwrap();
        }
    });
    ok(&r.run_env(
        &["login"],
        &[
            ("FAKE_LOGIN_USER", "42"),
            ("FAKE_LOGIN_EMAIL", "alex@example.test"),
        ],
    ));
    let env = [("INSTAADE_CONFIG_HOME", dir.path().to_str().unwrap())];
    let accounts = r.run_env(&["accounts", "--json"], &env);
    ok(&accounts);
    let rows = json_out(&accounts);
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["desktopSignedIn"], false);
    assert_eq!(rows[0]["signedIn"], true);
    assert_eq!(rows[0]["active"], true);
    assert_eq!(rows[0]["aliases"][0], "@default");
    let machines = r.run_env(&["ls", "--all", "--json"], &env);
    ok(&machines);
    assert_eq!(json_out(&machines), serde_json::json!([]));
    serve.join().unwrap();
}
