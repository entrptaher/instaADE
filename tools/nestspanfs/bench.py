#!/usr/bin/env python3
"""Coordinated, byte-verified two-machine benchmark. Run one copy at each end."""

import argparse
import errno
import hashlib
import json
import re
import socket
import statistics
import time
from pathlib import Path

HOME = Path.home()
STATE = HOME / ".local/share/nestspanfs"
if (STATE / "use-v1-layout").is_file():
    STATE = STATE.with_name("meshfs")
MOUNT = HOME / "shared"
VOLUME = Path("/insta_volume")
clock = time.monotonic_ns


def elapsed(start):
    return round((clock() - start) / 1e6, 3)


class Signal:
    """Control messages on the private metadata connection. No file bytes."""

    def __init__(self, password, tag, side):
        self.side = side
        self.prefix = "benchmark:" + tag + ":"
        self.sock = socket.create_connection(("127.0.0.1", 27341), timeout=95)
        self.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        self.file = self.sock.makefile("rb")
        self.cmd("AUTH", password)
        self.cmd("SELECT", 7)

    def response(self):
        line = self.file.readline().rstrip(b"\r\n")
        kind, data = line[:1], line[1:]
        if kind == b"*":
            if int(data) < 0:
                raise TimeoutError("missing benchmark peer")
            return [self.response() for _ in range(int(data))]
        if kind == b"$":
            return self.file.read(int(data) + 2)[:-2]
        if kind in (b":", b"+"):
            return data
        raise RuntimeError("metadata control channel failed")

    def cmd(self, *parts):
        parts = [str(x).encode() for x in parts]
        self.sock.sendall(
            b"*%d\r\n" % len(parts)
            + b"".join(b"$%d\r\n" % len(x) + x + b"\r\n" for x in parts)
        )
        return self.response()

    def send(self, value):
        k = self.prefix + ("b" if self.side == "a" else "a")
        self.cmd("RPUSH", k, json.dumps(value))
        self.cmd("EXPIRE", k, 180)

    def receive(self):
        return json.loads(self.cmd("BLPOP", self.prefix + self.side, 80)[1])

    def barrier(self, msg):
        self.send(msg)
        if self.receive() != msg:
            raise ValueError("peers are out of sync")


def observe(path, expected):
    before = clock()
    attempts = []
    while True:
        at = elapsed(before)
        try:
            status = "ok" if path.read_bytes() == expected else "other_bytes"
        except OSError as e:
            status = errno.errorcode.get(e.errno, "io_error")
        finish = elapsed(before)
        attempts.append([at, finish, status])
        if status == "ok" or finish >= 40000:
            return attempts
        time.sleep(0.04)


def trial(channel, path, payload, writer):
    if writer == channel.side:
        start = clock()
        path.write_bytes(payload)
        write_ms = elapsed(start)
        channel.send("read")
        ok = channel.receive()
        total_ms = elapsed(start)
        trace = channel.receive()
        if ok != "matched" or trace[-1][-1] != "ok":
            raise RuntimeError("peer did not receive the expected bytes")
        return {"write_ms": write_ms, "total_ms": total_ms, "trace": trace}
    if channel.receive() != "read":
        raise ValueError("missing write")
    trace = observe(path, payload)
    channel.send("matched" if trace[-1][-1] == "ok" else "timeout")
    channel.send(trace)
    if trace[-1][-1] != "ok":
        raise RuntimeError("read timed out")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag", help="same fresh trial label on both machines")
    parser.add_argument("--rounds", type=int, default=8)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    if not re.fullmatch("[a-z0-9-]{1,32}", args.tag) or not 1 <= args.rounds <= 100:
        parser.error("invalid trial arguments")
    if not MOUNT.is_mount() or not VOLUME.is_mount():
        parser.error("mounts missing")
    config = json.loads((STATE / "config.json").read_text())
    side = "a" if config["role"] == "host" else "b"
    channel = Signal(config["metadata"], args.tag, side)
    roots = {
        "raw": VOLUME / (".nestspanfs-bench-" + args.tag),
        "mesh": MOUNT / (".nestspanfs-bench-" + args.tag),
    }
    print("4 KiB files  |  timed to remote byte check", flush=True)
    with args.output.open("x") as stream:
        if side == "a":
            for root in roots.values():
                root.mkdir(mode=0o700)
        channel.barrier("start-" + str(args.rounds))
        for root in roots.values():
            start = clock()
            while not root.is_dir():
                if elapsed(start) > 40000:
                    raise TimeoutError("directory missing")
                time.sleep(0.1)
        channel.barrier("ready")
        values = {k: [] for k in roots}
        for n in range(args.rounds):
            for writer in ("a", "b"):
                if writer != side:
                    print(
                        f"Checking {writer.upper()}'s files  |  round {n + 1}",
                        flush=True,
                    )
                for mode in ("raw", "mesh") if n % 2 == 0 else ("mesh", "raw"):
                    data = hashlib.shake_256(f"{writer}-{n}".encode()).digest(4096)
                    path = roots[mode] / f"{writer}-{n // 2}"
                    row = trial(channel, path, data, writer)
                    if row:
                        row.update(
                            writer=writer,
                            round=n + 1,
                            mode=mode,
                            op="new" if n % 2 == 0 else "overwrite",
                        )
                        print(json.dumps(row), file=stream, flush=True)
                        values[mode].append(row["total_ms"])
                        print(
                            f"{'NestspanFS' if mode == 'mesh' else 'raw':10}  {row['total_ms']:8.2f} ms  |  bytes OK",
                            flush=True,
                        )
        channel.barrier("done")
        for mode, times in values.items():
            print(
                f"{'NestspanFS' if mode == 'mesh' else 'raw':10} median {statistics.median(times):8.2f} ms",
                flush=True,
            )
        if side == "a":
            for root in roots.values():
                for entry in root.iterdir():
                    if re.fullmatch(r"[ab]-[0-9]+", entry.name):
                        entry.unlink()
                root.rmdir()


if __name__ == "__main__":
    main()
