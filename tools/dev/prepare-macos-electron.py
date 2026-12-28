#!/usr/bin/env python3
"""Prepare a named development app without modifying the installed Electron."""

import hashlib
import pathlib
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile


def prepare(electron, output_root, tag):
    electron = pathlib.Path(electron).resolve()
    source = electron.parent.parent.parent
    contents = source / "Contents"
    if not source.name.endswith(".app") or electron.parent != contents / "MacOS":
        raise ValueError("Expected an Electron executable inside a macOS app bundle")
    if tag and not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,47}", tag):
        raise ValueError("Invalid development profile tag")
    name = f"TermLoop Next — {tag}" if tag else "TermLoop Next"
    # Include the installed runtime's file identities and the preparer itself
    # so upgrades and branding/signing changes invalidate the cache. Development
    # Electron distributions may have no outer CodeResources signature seal.
    digest = hashlib.sha256(pathlib.Path(__file__).read_bytes())
    for data in (str(source).encode(), name.encode(),
                 (contents / "Info.plist").read_bytes()):
        digest.update(data)
    for entry in sorted(source.rglob("*")):
        stat = entry.lstat()
        digest.update(str((entry.relative_to(source).as_posix(),
                           stat.st_size, stat.st_mtime_ns)).encode())
    root = pathlib.Path(output_root) / "desktop-runtime" / digest.hexdigest()
    app = root / "TermLoop Next.app"
    binary = app / "Contents/MacOS" / electron.name
    if binary.is_file():
        return binary
    root.parent.mkdir(parents=True, exist_ok=True)
    temporary = pathlib.Path(tempfile.mkdtemp(prefix=".prepare-", dir=root.parent))
    try:
        staged = temporary / app.name
        # APFS clones keep the large runtime on the existing Cargo build volume.
        # Preserve framework symlinks; dereferencing them duplicates frameworks.
        subprocess.run(["cp", "-cR", str(source), str(staged)], check=True)
        plist = staged / "Contents/Info.plist"
        with plist.open("rb") as stream:
            metadata = plistlib.load(stream)
        metadata["CFBundleName"] = name
        metadata["CFBundleDisplayName"] = name
        suffix = hashlib.sha256(tag.encode()).hexdigest()[:16] if tag else "main"
        metadata["CFBundleIdentifier"] = f"dev.termloop.next.development.{suffix}"
        with plist.open("wb") as stream:
            plistlib.dump(metadata, stream)
        # npm's development runtime can lack resource seals on helper apps as
        # well. Re-sign the development copy, preserving helper entitlements.
        subprocess.run(["codesign", "--force", "--deep", "--sign", "-",
                        "--preserve-metadata=entitlements,flags,runtime",
                        str(staged)], check=True)
        subprocess.run(["codesign", "--verify", "--deep", "--strict", str(staged)], check=True)
        try:
            temporary.rename(root)
        except OSError:
            if not binary.is_file():
                raise
        return binary
    finally:
        if temporary.exists():
            shutil.rmtree(temporary)


if __name__ == "__main__":
    if len(sys.argv) != 4:
        raise SystemExit("Usage: prepare-macos-electron.py ELECTRON CARGO_TARGET_DIR PROFILE_TAG")
    print(prepare(*sys.argv[1:]))
