import hashlib
import importlib.util
import json
import tempfile
import unittest
from importlib.machinery import SourceFileLoader
from pathlib import Path
from unittest.mock import AsyncMock, Mock, patch

from results import archived, combined, summarize

here = Path(__file__).parent
spec = importlib.util.spec_from_loader(
    "client", SourceFileLoader("client", str(here / "nestspanfs"))
)
app = importlib.util.module_from_spec(spec)
spec.loader.exec_module(app)


class MountTest(unittest.TestCase):
    def test_foreign_mount(self):
        path = Mock()
        path.is_mount.return_value = True
        path.is_symlink.return_value = False
        with patch.object(
            app.sp,
            "run",
            return_value=Mock(returncode=0, stdout="fuse.juicefs JuiceFS:other"),
        ) as run:
            with self.assertRaises(SystemExit):
                app.detach(path, {"name": "test"})
            self.assertEqual(run.call_count, 1)

    def test_nonempty_directory(self):
        with tempfile.TemporaryDirectory() as root:
            (Path(root) / "important").touch()
            with self.assertRaises(SystemExit):
                app.prepare(Path(root))

    def test_settling(self):
        old = {"gone": 1, "editing": 2}
        previous = {"editing": 3, "new": 4}
        current = {"editing": 5, "new": 4}
        self.assertEqual(
            list(app.settled(old, previous, current)),
            [("deleted", "gone"), ("created", "new")],
        )
        self.assertEqual(
            list(app.settled(old, current, current)), [("updated", "editing")]
        )
        self.assertEqual(list(app.settled(old, current, current)), [])

    def test_recover_with_journal(self):
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            cfg = {"name": "test"}
            md = root / ".test/metadata"
            md.mkdir(parents=True)
            fname = "checkpoint-123456abcdef.json"
            data = json.dumps(
                {
                    "Setting": {
                        "Name": "test",
                        "Storage": "file",
                        "Bucket": str(md.parent / "blocks") + "/",
                    }
                }
            ).encode()
            (md / fname).write_bytes(data)

            def load(args, check):
                f = Path(args[2].removeprefix("sqlite3://"))
                f.write_bytes(b"db")
                f.with_name(f.name + "-wal").write_bytes(b"pages")

            with (
                patch.multiple(
                    app,
                    VOLUME=root,
                    BASE=root,
                    RECOVERY=root / "view",
                    require_volume=Mock(),
                    system=Mock(),
                    owned_mount=Mock(return_value=True),
                ),
                patch.object(app.sp, "run", side_effect=load) as loader,
            ):
                with self.assertRaises(SystemExit):
                    app.recover(cfg, fname, "incorrect")
                loader.assert_not_called()
                app.recover(cfg, fname, hashlib.sha256(data).hexdigest())
                app.recover(cfg, None, None)
                self.assertEqual(
                    (root / "restore-store/meta.db-wal").read_bytes(), b"pages"
                )


class RouterTest(unittest.IsolatedAsyncioTestCase):
    async def test_switch_back(self):
        router = app.Router()
        with patch.object(
            app, "primary_available", AsyncMock(side_effect=[True, OSError(), True])
        ):
            for expected in [27344, 27345, 27344]:
                router.checked = -10
                self.assertEqual(await router.choose(), expected)


class Measurements(unittest.TestCase):
    def test_saved_evidence(self):
        rows = json.loads((here / "evidence/timings.json").read_text())
        stats = summarize(rows)
        self.assertEqual(stats["raw"]["saves"], 16)
        self.assertAlmostEqual(stats["raw"]["median"], 1032.2775)
        self.assertAlmostEqual(stats["mesh"]["median"], 62.749)
        self.assertAlmostEqual(stats["mesh"]["maximum"], 1062.033)
        self.assertEqual(stats["mesh"]["first_match"], 16)
        with self.assertRaises(ValueError):
            summarize(rows[:-1])
        with self.assertRaises(ValueError):
            summarize(rows + [rows[0]])
        rows[0]["trace"][-1][-1] = "error"
        with self.assertRaises(ValueError):
            summarize(rows)

    def test_benchmark_table(self):
        runs = archived()
        labels = [
            "[1 · recorded](timings.json)",
            "[2](repeat2.json)",
            "[3](repeat3.json)",
            "Combined",
        ]
        lines = []
        for title, stats in zip(
            labels, [summarize(r) for r in runs] + [combined(runs)]
        ):
            raw = stats["raw"]["median"]
            mesh = stats["mesh"]["median"]
            lines.append(
                f"| {title} | {stats['raw']['saves']} | {raw:.2f} | {mesh:.2f} | {raw / mesh:.2f}× |"
            )
        table = (here / "evidence/README.md").read_text()
        self.assertEqual(
            lines,
            [
                line
                for line in table.splitlines()
                if line.startswith(("| [", "| Combined"))
            ],
        )
        self.assertEqual(combined(runs)["mesh"]["first_match"], 48)

    def test_video_transcript(self):
        rows = json.loads((here / "evidence/timings.json").read_text())
        events = json.loads((here / "evidence/bench.json").read_text())
        for side in ("a", "b"):
            actual = [
                line
                for _, writer, line in events
                if writer == side and "bytes OK" in line
            ]
            expected = [
                f"{r['mode']:5}  {r['total_ms']:8.2f} ms  |  bytes OK"
                for r in rows
                if r["writer"] == side
            ]
            self.assertEqual(actual, expected)


if __name__ == "__main__":
    unittest.main()
