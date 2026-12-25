"""Native helper preparation tests using inert synthetic ELF bytes."""

import hashlib
import json
from pathlib import Path
import shutil
import stat
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
from vault_helper import CONFIG, prepare_native_vault


class VaultPreparation(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        cpu = patch("vault_helper.platform.machine", return_value="x86_64")
        cpu.start()
        self.addCleanup(cpu.stop)
        elf = bytearray(64)
        elf[:7] = b"\x7fELF\x02\x01\x01"
        elf[16:18] = (3).to_bytes(2, "little")
        elf[18:20] = (62).to_bytes(2, "little")
        self.source = self.root / "verified-helper"
        self.source.write_bytes(elf)
        self.source.chmod(0o755)
        self.digest = hashlib.sha256(elf).hexdigest()

    def test_clean_restores_helper_from_pinned_config(self):
        output = prepare_native_vault(self.root, self.source, self.digest)
        config = self.root / CONFIG
        self.assertEqual(stat.S_IMODE(config.stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(output.stat().st_mode), 0o755)
        shutil.rmtree(self.root / "target")
        self.assertFalse(output.exists())
        self.assertEqual(prepare_native_vault(self.root), output)
        self.assertEqual(output.read_bytes(), self.source.read_bytes())

    def test_changed_source_never_staged(self):
        output = prepare_native_vault(self.root, self.source, self.digest)
        old = output.read_bytes()
        self.source.write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "pinned SHA-256"):
            prepare_native_vault(self.root)
        self.assertEqual(output.read_bytes(), old)

    def test_group_writable_destination_rejected(self):
        target = self.root / "target"
        target.mkdir()
        target.chmod(0o775)
        with self.assertRaisesRegex(ValueError, "trusted local directory"):
            prepare_native_vault(self.root, self.source, self.digest)
        self.assertFalse((target / "release").exists())

    def test_wrong_target_rejected_without_staging(self):
        with patch("vault_helper.platform.machine", return_value="aarch64"):
            with self.assertRaisesRegex(ValueError, "matching native"):
                prepare_native_vault(self.root, self.source, self.digest)
        self.assertFalse((self.root / "target").exists())

    def test_no_configuration(self):
        self.assertIsNone(prepare_native_vault(self.root))

    def test_volatile_source_not_registered(self):
        target = self.root / "target"
        target.mkdir()
        source = self.source.rename(target / "verified-helper")
        with self.assertRaisesRegex(ValueError, "outside target"):
            prepare_native_vault(self.root, source, self.digest)
        self.assertFalse((self.root / CONFIG).exists())

    def test_writable_pin_configuration_rejected(self):
        prepare_native_vault(self.root, self.source, self.digest)
        (self.root / CONFIG).chmod(0o666)
        with self.assertRaisesRegex(ValueError, "Untrusted vault configuration"):
            prepare_native_vault(self.root)

    def test_symlink_destination_rejected(self):
        output = prepare_native_vault(self.root, self.source, self.digest)
        output.unlink()
        output.symlink_to(self.source)
        with self.assertRaisesRegex(ValueError, "Unsafe vault helper"):
            prepare_native_vault(self.root)
        self.assertTrue(output.is_symlink())

    def test_malformed_configuration_rejected(self):
        config = self.root / CONFIG
        config.parent.mkdir()
        config.write_text(json.dumps({"source": str(self.source)}))
        with self.assertRaisesRegex(ValueError, "Invalid local vault"):
            prepare_native_vault(self.root)

    def test_target_symlink_rejected(self):
        (self.root / "target").symlink_to(self.root / "elsewhere")
        with self.assertRaises(OSError):
            prepare_native_vault(self.root, self.source, self.digest)

    def test_unchanged_helper_not_replaced(self):
        output = prepare_native_vault(self.root, self.source, self.digest)
        inode = output.stat().st_ino
        prepare_native_vault(self.root)
        self.assertEqual(output.stat().st_ino, inode)


if __name__ == "__main__":
    unittest.main()
