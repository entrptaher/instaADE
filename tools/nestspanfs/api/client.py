"""CLI for the event stream, file history and one-way mirrors."""

import argparse
import ctypes
import fcntl
import hashlib
import http.client
import json
import os
import select
import struct
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode, urlsplit
from urllib.request import HTTPRedirectHandler, ProxyHandler, Request, build_opener

RESERVED = {".config", ".control", ".accesslog", ".stats", ".trash", ".jfs", "._jfs"}


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *_args):
        raise ValueError("redirect refused")


def safe(name):
    return (
        name
        and "\\" not in name
        and all(
            c not in RESERVED | {"", ".", ".."} and not c.startswith(".nestspan-tmp-")
            for c in name.split("/")
        )
        and all(ord(c) >= 32 and ord(c) != 127 for c in name)
    )


class Client:
    def __init__(self, base, remote=False, device=False):
        self.url = os.getenv("NESTSPAN_URL", "") if remote else ""
        self.url = self.url.rstrip("/") or "http://127.0.0.1:27346"
        u = urlsplit(self.url)
        if (
            not u.hostname
            or u.username
            or u.password
            or u.query
            or u.fragment
            or u.path
            or (u.scheme != "https" and self.url != "http://127.0.0.1:27346")
        ):
            raise ValueError("Use a bare HTTPS origin")
        self.session = None
        self.key = ""
        if not remote:
            self.key = (base / "api-token").read_text().strip()
        elif not device and os.getenv("NESTSPAN_TOKEN_FILE"):
            self.key = Path(os.environ["NESTSPAN_TOKEN_FILE"]).read_text().strip()
        elif not device and not os.getenv("NESTSPAN_URL"):
            self.key = (base / "api-token").read_text().strip()
        else:
            self.session = base / (
                "device-" + hashlib.sha256(self.url.encode()).hexdigest() + ".json"
            )
        self.opener = build_opener(NoRedirect, ProxyHandler({}))

    def remember(self, result):
        result["expires"] = time.time() + result["expires_in"]
        with tempfile.NamedTemporaryFile(
            dir=self.session.parent, delete=False, mode="w"
        ) as f:
            json.dump(result, f)
        os.replace(f.name, self.session)

    def login(self):
        self.session.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        device = self.get("auth/device/start", "POST", {})
        print(
            "On the trusted owner machine run nestspanfs approve",
            device["code"],
            flush=True,
        )
        for _ in range(100):
            time.sleep(3)
            result = self.get("auth/device/poll", "POST", {"secret": device["secret"]})
            if not result.get("pending"):
                self.remember(result)
                print("Device approved", result["id"])
                return
        raise ValueError("login expired")

    def access(self):
        if not self.session:
            return self.key
        if not self.session.exists():
            raise ValueError("Run nestspanfs login first")
        with self.session.with_suffix(".lock").open("a") as guard:
            fcntl.flock(guard, fcntl.LOCK_EX)
            result = json.loads(self.session.read_text())
            if result["expires"] < time.time() + 45:
                result = self.get(
                    "auth/refresh", "POST", {"refresh": result["refresh"]}
                )
                self.remember(result)
            return result["access"]

    def call(self, route, method="GET", data=None, **query):
        public = route in ("auth/device/start", "auth/device/poll", "auth/refresh")
        key = "" if public else self.access()
        body = (
            data
            if isinstance(data, bytes)
            else json.dumps(data).encode()
            if data is not None
            else None
        )
        req = Request(
            self.url + "/" + route + "?" + urlencode(query),
            method=method,
            data=body,
            headers={
                "Authorization": "Bearer " + key,
                "Content-Type": "application/json",
            },
        )
        return self.opener.open(req, timeout=45)

    def get(self, *a, **kw):
        with self.call(*a, **kw) as response:
            return json.load(response)


def new_directories(client, changed, after):
    # A directory created on another FUSE client produces no local inotify event.
    # Ask the main thread to cover it, including files written before registration.
    while True:
        try:
            with client.call("sync/stream", after=after) as f:
                for line in f:
                    if line.startswith(b"data: "):
                        event = json.loads(line[6:])
                        after = event["id"]
                        if event["kind"] == "dir":
                            changed.set()
        except (OSError, http.client.HTTPException):
            pass
        time.sleep(1)


def inotify(root, client):
    # Each Linux mount sees local writes only. Relay names to the single host.
    libc = ctypes.CDLL(None, use_errno=True)
    fd = libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
    if fd < 0:
        raise OSError(ctypes.get_errno(), "inotify unavailable")
    folders = {}

    def register(directory):
        wd = libc.inotify_add_watch(
            fd,
            os.fsencode(directory),
            0x8 | 0x40 | 0x80 | 0x100 | 0x200 | 0x400 | 0x800 | 0x02000000 | 0x01000000,
        )
        if wd < 0:
            raise OSError(ctypes.get_errno(), "could not watch folder")
        folders[wd] = directory
        for child in directory.iterdir():
            if safe(child.name) and not child.is_symlink() and child.is_dir():
                register(child)

    changed = threading.Event()
    cursor = client.get("usage")["cursor"]
    threading.Thread(
        target=new_directories, args=(client, changed, cursor), daemon=True
    ).start()
    register(root)
    client.get("internal/reconcile", "POST", {})
    while root.is_mount():
        ready = select.select([fd], [], [], 0.35)[0]
        rebuild = changed.is_set()
        if not ready and not rebuild:
            continue
        data = os.read(fd, 65536) if ready else b""
        offset = 0
        names = set()
        while offset < len(data):
            wd, mask, _, length = struct.unpack_from("iIII", data, offset)
            offset += 16
            name = os.fsdecode(data[offset : offset + length].split(b"\0")[0])
            offset += length
            if mask & (0x4000 | 0x400 | 0x800 | 0x8000):
                rebuild = True
                continue
            if wd not in folders or not safe(name):
                continue
            p = folders[wd] / name
            if mask & 0x40000000:
                # A directory move can change many relative names.
                rebuild = True
                continue
            if mask & 0x100:
                continue  # file creation is followed by CLOSE_WRITE
            names.add(p.relative_to(root).as_posix())
        if rebuild:
            changed.clear()
            os.close(fd)
            fd = libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
            if fd < 0:
                raise OSError(ctypes.get_errno(), "inotify unavailable")
            folders.clear()
            register(root)
            client.get("internal/reconcile", "POST", {})
            continue
        for name in sorted(names):
            try:
                client.get("internal/change", "POST", {}, path=name)
            except HTTPError as e:
                if e.code not in (409, 413, 400, 507):
                    raise


def mirror_item(client, root, item):
    p = item["path"]
    if not safe(p):
        raise ValueError("invalid mirror path")
    target = root / p
    for part in [target, *target.parents]:
        if part == root:
            break
        if part.is_symlink():
            raise ValueError("symlink in mirror")
    if item["kind"] == "delete":
        if target.is_dir():
            target.rmdir()
        else:
            target.unlink(missing_ok=True)
    elif item["kind"] == "dir":
        target.mkdir(parents=True, exist_ok=True)
    else:
        target.parent.mkdir(parents=True, exist_ok=True)
        with client.call("file", path=p, version=item["id"]) as f:
            content = f.read()

        if hashlib.sha256(content).hexdigest() != item["digest"]:
            raise ValueError("mirror checksum mismatch")
        with tempfile.NamedTemporaryFile(dir=target.parent, delete=False) as temp:
            temp.write(content)
        os.replace(temp.name, target)


def follow(client, args):
    after = args.after
    mirror = args.action == "mirror"
    prefix = getattr(args, "prefix", None)
    if mirror:
        root = Path(args.path).resolve()
        shared = (Path.home() / "shared").resolve()
        if root.is_relative_to(shared):
            raise ValueError("mirror outside the source mount")
        root.mkdir(mode=0o700, parents=True, exist_ok=True)
        if any(root.iterdir()):
            raise ValueError("mirror requires an empty directory")
        # Start from current heads. Replay anything that raced with this snapshot.
        after = client.get("usage")["cursor"]

        def copy(p):
            for entry in client.get("list", path=p):
                mirror_item(client, root, entry)
                if entry["kind"] == "dir":
                    copy(entry["path"])

        copy("")
        print("Mirror ready", flush=True)
        if args.once:
            return
    if after is None:
        after = client.get("usage")["cursor"]
    while True:
        try:
            with client.call("sync/stream", after=after) as f:
                for line in f:
                    if not line.startswith(b"data: "):
                        continue
                    event = json.loads(line[6:])
                    if prefix is not None:
                        after = event["id"]
                        if event["path"].rpartition("/")[0] != prefix:
                            continue
                    if mirror:
                        mirror_item(client, root, event)
                    print(json.dumps(event), flush=True)
                    after = event["id"]
                    if args.once:
                        return
        except HTTPError:
            raise
        except (URLError, ConnectionError, TimeoutError, http.client.HTTPException):
            pass
        time.sleep(1)


def cli(base, argv):
    parser = argparse.ArgumentParser(prog="nestspanfs")
    cmds = parser.add_subparsers(dest="action", required=True)
    for name in [
        "login",
        "logout",
        "get",
        "put",
        "ls",
        "mkdir",
        "mv",
        "rm",
        "history",
        "restore",
        "events",
        "mirror",
        "audit",
        "usage",
        "approve",
        "revoke",
        "prune",
    ]:
        p = cmds.add_parser(name)
        if name in ("history", "restore", "mirror", "approve", "revoke"):
            p.add_argument("path")
        if name in ("put", "get", "mkdir", "rm", "mv"):
            p.add_argument("path")
        if name == "ls":
            p.add_argument("path", nargs="?", default="")
        if name == "mv":
            p.add_argument("to")
        if name == "get":
            p.add_argument("--version", type=int)
        if name == "restore":
            p.add_argument("version", type=int)
        if name == "prune":
            p.add_argument("--keep", type=int, required=True)
        if name in ("events", "mirror"):
            p.add_argument("--once", action="store_true")
            p.set_defaults(after=None)
        if name == "events":
            p.add_argument("--after", type=int)
    args = parser.parse_args(argv)
    c = Client(base, remote=True, device=args.action in ("login", "logout"))
    if args.action == "login":
        return c.login()
    if args.action == "logout":
        c.get("auth/logout", "POST", {})
        c.session.unlink()
        return
    if args.action in ("events", "mirror"):
        return follow(c, args)
    if args.action == "get":
        query = {} if args.version is None else {"version": args.version}
        with c.call("file", path=args.path, **query) as f:
            sys.stdout.buffer.write(f.read())
        return
    if args.action == "ls":
        result = c.get("list", path=args.path)
    elif args.action == "put":
        data = sys.stdin.buffer.read(16 * 1024 * 1024 + 1)
        if len(data) > 16 * 1024 * 1024:
            raise ValueError("File exceeds 16 MiB")
        result = c.get("file", "PUT", data, path=args.path)
    elif args.action == "mkdir":
        result = c.get("mkdir", "POST", {}, path=args.path)
    elif args.action == "mv":
        result = c.get("rename", "POST", {"to": args.to}, path=args.path)
    elif args.action == "rm":
        result = c.get("file", "DELETE", path=args.path)
    elif args.action == "history":
        result = c.get("versions", path=args.path)
    elif args.action == "restore":
        result = c.get("restore", "POST", {}, path=args.path, version=args.version)
    elif args.action == "prune":
        result = c.get("retention", "POST", {"keep": args.keep})
    elif args.action == "approve":
        result = c.get("auth/device/approve", "POST", {"code": args.path})
    elif args.action == "revoke":
        result = c.get("auth/revoke", "POST", {"id": args.path})
    else:
        result = c.get(args.action)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    os.umask(0o077)
    try:
        cli(Path.home() / ".local/share/nestspanfs", sys.argv[1:])
    except (OSError, ValueError, KeyError) as e:
        sys.exit(str(e))
