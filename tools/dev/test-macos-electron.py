import importlib.util
import pathlib
import plistlib
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location(
    "macos_electron", pathlib.Path(__file__).with_name("prepare-macos-electron.py"))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)


class MacosElectronTest(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = pathlib.Path(self.temporary.name)
        self.source = self.root / "Electron.app"
        contents = self.source / "Contents"
        (contents / "MacOS").mkdir(parents=True)
        (contents / "_CodeSignature").mkdir()
        self.electron = contents / "MacOS/Electron"
        self.electron.write_text("executable fixture")
        self.seal = contents / "_CodeSignature/CodeResources"
        self.seal.write_text("resource seal v1")
        self.plist = contents / "Info.plist"
        self.plist.write_bytes(plistlib.dumps({
            "CFBundleName": "Electron", "CFBundleExecutable": "Electron",
            "CFBundleIdentifier": "com.github.Electron",
        }))
        (contents / "alias").symlink_to("MacOS")
        self.output = self.root / "build output"
        self.commands = []

    def run_command(self, command, **kwargs):
        self.commands.append(command)
        if command[0] == "cp":
            shutil.copytree(command[-2], command[-1], symlinks=True)

    def prepare(self, tag=""):
        with patch.object(module.subprocess, "run", side_effect=self.run_command):
            return module.prepare(self.electron, self.output, tag)

    def test_branding_is_isolated_and_cached(self):
        original = self.plist.read_bytes()
        binary = self.prepare()
        metadata = plistlib.loads((binary.parent.parent / "Info.plist").read_bytes())
        self.assertEqual(metadata["CFBundleName"], "TermLoop Next")
        self.assertEqual(metadata["CFBundleDisplayName"], "TermLoop Next")
        self.assertEqual(metadata["CFBundleIdentifier"], "dev.termloop.next.development.main")
        self.assertEqual(metadata["CFBundleExecutable"], binary.name)
        self.assertTrue((binary.parent.parent / "alias").is_symlink())
        self.assertEqual(self.plist.read_bytes(), original)
        self.assertEqual(self.prepare(), binary)
        self.assertEqual(len(self.commands), 3)
        tagged = self.prepare("name-fix")
        metadata = plistlib.loads((tagged.parent.parent / "Info.plist").read_bytes())
        self.assertEqual(metadata["CFBundleDisplayName"], "TermLoop Next — name-fix")
        self.assertNotEqual(tagged, binary)

    def test_electron_upgrade_invalidates_cache(self):
        first = self.prepare()
        self.seal.write_text("resource seal v2")
        self.assertNotEqual(self.prepare(), first)

    def test_runtime_without_outer_signature_is_supported(self):
        self.seal.unlink()
        self.assertTrue(self.prepare().is_file())

    def test_signing_failure_does_not_publish(self):
        def fail_signing(command, **kwargs):
            self.run_command(command, **kwargs)
            if command[0] == "codesign":
                raise subprocess.CalledProcessError(1, command)
        with patch.object(module.subprocess, "run", side_effect=fail_signing):
            with self.assertRaises(subprocess.CalledProcessError):
                module.prepare(self.electron, self.output, "")
        self.assertEqual(list((self.output / "desktop-runtime").iterdir()), [])


if __name__ == "__main__":
    unittest.main()
