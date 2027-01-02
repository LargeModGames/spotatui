"""Exercise the actual GUI build script in a dependency-free Cargo package."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


def build(root):
    output = subprocess.check_output(
        ["cargo", "build", "--offline", "--features", "gui", "--message-format=json"],
        cwd=root,
        env=dict(os.environ, CARGO_TARGET_DIR=str(root / "target")),
        text=True,
    )
    binary, = (
        event for event in map(json.loads, output.splitlines())
        if event.get("executable") and "bin" in event["target"]["kind"]
    )
    contents = subprocess.check_output([binary["executable"]], text=True)
    return binary["fresh"], contents.splitlines()


class GuiAssets(unittest.TestCase):
    def test_build_reuse_and_asset_invalidation(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "Cargo.toml").write_text(
                '[package]\nname = "asset-test"\nversion = "0.0.0"\nedition = "2021"\n'
                '[features]\ngui = []\n[workspace]\n'
            )
            shutil.copyfile(Path(__file__).resolve().parents[1] / "build.rs", root / "build.rs")
            (root / "src").mkdir()
            (root / "src/main.rs").write_text(
                'const ASSETS: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/gui_assets.rs"));\n'
                'fn main() { for (name, data) in ASSETS { println!("{name}:{}", data.len()); } }\n'
            )
            gui = root / "gui"
            gui.mkdir()
            self.assertEqual(build(root), (False, []))
            self.assertEqual(build(root), (True, []))
            dist = gui / "dist"
            dist.mkdir()
            index = dist / "index.html"
            index.write_bytes(b"first")
            self.assertEqual(build(root), (False, ["index.html:5"]))
            self.assertEqual(build(root), (True, ["index.html:5"]))
            (gui / "unbuilt.ts").write_text("export {}")
            self.assertEqual(build(root), (True, ["index.html:5"]))
            index.write_bytes(b"second")
            self.assertEqual(build(root), (False, ["index.html:6"]))
            index.unlink()
            dist.rmdir()
            self.assertEqual(build(root), (False, []))
            self.assertEqual(build(root), (True, []))


if __name__ == "__main__":
    unittest.main()
