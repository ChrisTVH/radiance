"""Offline source-preparation checks with a tiny synthetic crate."""

import importlib.util
import io
import json
from pathlib import Path
import concurrent.futures
import contextlib
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
SPEC = importlib.util.spec_from_file_location(
    "prepare_input_deps", Path(__file__).resolve().parents[1] / "prepare-input-deps.py"
)
tool = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(tool)
PACKAGE = "example-1.2.3"


def archive(entries):
    result = io.BytesIO()
    with tarfile.open(fileobj=result, mode="w:gz") as obj:
        for filename, value, kind in entries:
            member = tarfile.TarInfo(filename)
            member.type = kind
            member.size = len(value)
            obj.addfile(member, io.BytesIO(value))
    return result.getvalue()


class Preparation(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.spec = self.root / "spec"
        self.archives = self.root / "archives"
        self.archives.mkdir()
        (self.spec / "patches").mkdir(parents=True)
        self.file = self.archives / (PACKAGE + ".crate")
        self.file.write_bytes(archive([(PACKAGE + "/file", b"original\n", tarfile.REGTYPE)]))
        self.patch = self.spec / "patches" / (PACKAGE + ".patch")
        self.patch.write_bytes(b"--- a/file\n+++ b/file\n@@ -1 +1 @@\n-original\n+patched\n")
        expected = self.root / "reference"
        expected.mkdir()
        (expected / "file").write_bytes(b"patched\n")
        record = {"tree": tool.tree_digest(expected), "archive": tool.digest(self.file.read_bytes()),
                  "patch": tool.digest(self.patch.read_bytes())}
        (self.spec / "manifest.json").write_text(json.dumps({PACKAGE: record}))

    def run_prepare(self):
        return tool.prepare(self.root, self.spec, self.archives)

    def test_repeated_and_concurrent_offline_preparation(self):
        with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
            out = list(pool.map(lambda _: self.run_prepare(), range(3)))
        self.assertEqual(len(set(out)), 1)
        self.assertEqual((out[0] / PACKAGE / "file").read_bytes(), b"patched\n")
        self.file.unlink()
        self.assertEqual(self.run_prepare(), out[0])

    def test_complete_cli_requires_pin_but_input_only_needs_no_helper(self):
        args = ["prepare-input-deps.py", "--archive-dir", str(self.archives)]
        with (patch.object(tool, "SPEC", self.spec), patch.object(tool, "ROOT", self.root),
              patch.object(sys, "argv", args)):
            with self.assertRaisesRegex(SystemExit, "not configured"):
                tool.main()
            args.append("--input-only")
            with contextlib.redirect_stdout(io.StringIO()):
                tool.main()
        self.assertFalse((self.root / "target/release/radiance-gocryptfs").exists())

    def test_bad_archive_publishes_nothing(self):
        self.file.write_bytes(b"corrupt")
        with self.assertRaisesRegex(ValueError, "pinned SHA-256"):
            self.run_prepare()
        self.assertEqual(list((self.root / "target" / "input-deps").iterdir()), [])

    def test_changed_patch_rejected_even_with_prepared_tree(self):
        self.run_prepare()
        self.patch.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "Patch does not match"):
            self.run_prepare()

    def test_modified_prepared_file_is_not_overwritten(self):
        target = self.run_prepare() / PACKAGE / "file"
        target.write_bytes(b"local edit")
        with self.assertRaisesRegex(ValueError, "differs from its pin"):
            self.run_prepare()
        self.assertEqual(target.read_bytes(), b"local edit")

    def test_missing_archive(self):
        self.file.unlink()
        with self.assertRaisesRegex(ValueError, "Missing"):
            self.run_prepare()

    def test_unsupported_members_rejected(self):
        for filename, kind in [(PACKAGE + "/../outside", tarfile.REGTYPE),
                               (PACKAGE + "/link", tarfile.SYMTYPE),
                               (PACKAGE + "/other", tarfile.LNKTYPE)]:
            with self.subTest(filename=filename), self.assertRaises(ValueError):
                tool.unpack(archive([(filename, b"", kind)]), self.root / "scratch", PACKAGE)
        self.assertFalse((self.root / "outside").exists())

    def test_output_symlink_rejected(self):
        (self.root / "target").mkdir()
        (self.root / "target" / "input-deps").symlink_to(self.archives)
        with self.assertRaisesRegex(ValueError, "Not a local"):
            self.run_prepare()

    def test_target_symlink_rejected(self):
        (self.root / "target").symlink_to(self.archives)
        with self.assertRaisesRegex(ValueError, "Not a local target"):
            self.run_prepare()

    def test_clean_rebuilds_generated_sources(self):
        import shutil
        bundle = self.run_prepare()
        self.assertEqual(bundle.parent, self.root / "target" / "input-deps")
        shutil.rmtree(self.root / "target")
        self.assertFalse(bundle.exists())
        self.assertEqual(self.run_prepare(), bundle)
        self.assertEqual((bundle / PACKAGE / "file").read_bytes(), b"patched\n")

    def test_unexpected_patched_tree_never_published(self):
        pins = self.spec / "manifest.json"
        contents = json.loads(pins.read_bytes())
        contents[PACKAGE]["tree"] = "0" * 64
        pins.write_text(json.dumps(contents))
        with self.assertRaisesRegex(ValueError, "differs from its pin"):
            self.run_prepare()
        self.assertEqual(list((self.root / "target" / "input-deps").iterdir()), [])


if __name__ == "__main__":
    unittest.main()
