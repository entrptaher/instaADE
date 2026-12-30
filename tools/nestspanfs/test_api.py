import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

from api import client
from test_nestspanfs import app


class ClientTest(unittest.TestCase):
    def test_watch_subscribes_after_current_cursor(self):
        fake = Mock()
        fake.get.return_value = {"cursor": 2}
        event = {"id": 4, "path": "notes/update", "kind": "file"}
        fake.call.return_value = io.BytesIO(
            b'data: {"id":3,"path":"unrelated"}\n\n'
            + b"data: "
            + json.dumps(event).encode()
            + b"\n\n"
        )
        with tempfile.TemporaryDirectory() as d:
            folder = Path(d).resolve()
            (folder / "notes").mkdir()
            api = Path(__file__).resolve().parent / "api"
            with (
                patch.multiple(
                    app,
                    API=api,
                    SHARED=folder,
                    settings=Mock(return_value={}),
                    owned_mount=Mock(return_value=True),
                ),
                patch.object(
                    sys,
                    "argv",
                    ["nestspanfs", "watch", str(folder / "notes"), "--once"],
                ),
                patch.object(
                    app.runpy,
                    "run_path",
                    return_value={
                        "Client": Mock(return_value=fake),
                        "follow": client.follow,
                    },
                ),
                patch.object(sys, "stdout", new_callable=io.StringIO) as log,
                patch.object(os, "umask"),
            ):
                app.main()
                self.assertEqual(json.loads(log.getvalue().splitlines()[-1]), event)
                fake.call.assert_called_once_with("sync/stream", after=2)

    def test_remote_refuses_unprotected_origins(self):
        with (
            patch.dict(os.environ, {"NESTSPAN_URL": "http://example.invalid"}),
            self.assertRaises(ValueError),
        ):
            client.Client(Path.cwd(), remote=True)

    def test_mirror_rejects_traversal_and_links(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            (root / "link").symlink_to(root)
            for path in ["../a", "link/outside", "/absolute", ".trash/data"]:
                with self.assertRaises(ValueError):
                    client.mirror_item(None, root, {"path": path, "kind": "file"})

    def test_device_cli_uses_new_refresh_token(self):
        with (
            tempfile.TemporaryDirectory() as root,
            patch.dict(
                os.environ, {"NESTSPAN_URL": "https://example.invalid"}, clear=True
            ),
        ):
            c = client.Client(Path(root), remote=True)
            c.remember({"access": "old", "refresh": "previous", "expires_in": -1})
            with patch.object(
                c,
                "get",
                return_value={
                    "access": "current",
                    "refresh": "next",
                    "expires_in": 900,
                },
            ) as get:
                self.assertEqual(c.access(), "current")
                self.assertEqual(c.access(), "current")
                get.assert_called_once_with(
                    "auth/refresh", "POST", {"refresh": "previous"}
                )
            self.assertEqual(json.loads(c.session.read_text())["refresh"], "next")
            self.assertEqual(c.session.stat().st_mode & 0o077, 0)
