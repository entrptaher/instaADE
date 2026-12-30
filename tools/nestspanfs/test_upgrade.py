"""Exercise the migration in a fake home without touching a system service."""

import hashlib
import json
import os
import socket
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from test_nestspanfs import app, here


class UpgradeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.old = self.home / ".local/share/meshfs"
        self.new = self.old.with_name("nestspanfs")
        self.bin = self.home / ".local/bin"
        self.unit = self.home / ".config/systemd/user/meshfs@.service"
        for d in (self.bin, self.old, self.unit.parent):
            d.mkdir(parents=True)
        self.machine = self.home / "machine"
        self.machine.write_text("fixture")
        self.conf = self.old / "config.json"
        self.conf.write_text(
            json.dumps(
                {
                    "machine": hashlib.sha256(
                        ("fixture" + socket.gethostname()).encode()
                    ).hexdigest(),
                    "name": "meshfs-" + "a" * 16,
                    "role": "host",
                }
            )
        )
        self.unit.write_text(
            "[Service]\nExecStart=%h/.local/bin/meshfs service %i\nWorkingDirectory=%h/.local/share/meshfs\n"
        )
        (self.bin / "meshfs").write_text("# MeshFS client for Debian Linux. Fixture\n")
        mock = self.bin / "systemctl"
        mock.write_text('#!/bin/sh\necho "$@" >> "$HOME/actions"\necho active\n')
        mock.chmod(0o700)
        self.source = self.home / "source"
        self.source.mkdir()
        for name in ("nestspanfs", "bench.py", "install.sh", "upgrade.sh"):
            code = (here / name).read_text()
            (self.source / name).write_text(
                code.replace('Path("/etc/machine-id")', '(HOME / "machine")')
            )

    def upgrade(self, success=True):
        env = dict(
            os.environ,
            HOME=str(self.home),
            PATH=str(self.bin) + os.pathsep + os.environ["PATH"],
        )
        r = subprocess.run(
            ["bash", "upgrade.sh"],
            cwd=self.source,
            env=env,
            check=False,
            capture_output=True,
            text=True,
        )
        self.assertEqual(r.returncode == 0, success, r.stderr)
        return r.stdout

    def test_upgrade_preserves_identity_and_does_not_restart(self):
        before = self.conf.read_bytes()
        self.assertIn("NestspanFS", self.upgrade())
        self.assertFalse((self.bin / "meshfs").exists())
        self.assertTrue((self.new / "rollback/original-cli").is_file())
        self.assertIn("bin/nestspanfs service %i", self.unit.read_text())
        self.assertIn("share/meshfs", self.unit.read_text())
        unrelated = self.bin / "meshfs"
        unrelated.write_text("Other project")
        self.upgrade()
        self.assertEqual(unrelated.read_text(), "Other project")
        self.assertEqual(before, self.conf.read_bytes())
        commands = (self.home / "actions").read_text().splitlines()
        self.assertIn("--user daemon-reload", commands)
        self.assertTrue(
            all(
                cmd.startswith(("--user is-active meshfs@", "--user daemon-reload"))
                for cmd in commands
            )
        )

    def test_foreign_installation_left_alone(self):
        for name in ("meshfs", "nestspanfs"):
            with self.subTest(name=name):
                path = self.bin / name
                before = path.read_bytes() if path.exists() else None
                path.write_text("foreign")
                self.upgrade(False)
                self.assertEqual(path.read_text(), "foreign")
                self.assertFalse(self.new.exists())
                if before is not None:
                    path.write_bytes(before)

    def test_new_install_and_legacy_volume_pairing(self):
        with patch.multiple(
            app, HOME=self.home, BASE=self.new, system=unittest.mock.Mock()
        ):
            app.install_units()
            self.assertEqual(app.unit("mount"), "nestspanfs@mount.service")
            self.assertIn(
                "bin/nestspanfs service",
                (self.unit.parent / "nestspanfs@.service").read_text(),
            )
            for prefix in ("meshfs", "nestspanfs"):
                name = prefix + "-" + "1" * 16
                self.assertTrue(app.NAME.fullmatch(name))
                self.assertEqual(app.storage_user({"name": name}), prefix)
            self.assertFalse(app.NAME.fullmatch("foreign-" + "1" * 16))
