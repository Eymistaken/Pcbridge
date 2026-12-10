"""The release's Nix files: which PyPI wheel each pin becomes, and what is written.

packaging/nix/generate.py picks, for each pin of packaging/constraints.txt
and each Python, the wheel pip would install on x86_64 glibc Linux, and
fills packaging/nix/package.nix and latest.nix with them. A wrong pick
builds against the wrong ABI; a stray character would end up inside Nix.
"""

from __future__ import annotations

import importlib.util
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "packaging" / "nix" / "generate.py"
SHA = "a" * 64


def load():
    spec = importlib.util.spec_from_file_location("nix_generate", SCRIPT)
    mod = importlib.util.module_from_spec(spec)
    sys.modules["nix_generate"] = mod
    spec.loader.exec_module(mod)
    return mod


gen = load()


def wheel(name: str) -> dict:
    return {"filename": name, "packagetype": "bdist_wheel", "url": f"https://files.example/{name}",
            "digests": {"sha256": SHA}}


class RankTests(unittest.TestCase):
    def test_the_own_abi_beats_the_stable_abi_and_a_pure_wheel(self) -> None:
        own = "x-1-cp313-cp313-manylinux_2_17_x86_64.manylinux2014_x86_64.whl"
        abi3 = "x-1-cp39-abi3-manylinux_2_17_x86_64.whl"
        pure = "x-1-py3-none-any.whl"
        files = [wheel(pure), wheel(abi3), wheel(own)]
        self.assertEqual(gen.pick(files, "3.13")["filename"], own)
        self.assertEqual(gen.pick(files[:2], "3.13")["filename"], abi3)
        self.assertEqual(gen.pick(files[:1], "3.13")["filename"], pure)

    def test_the_newest_glibc_wins_among_equals(self) -> None:
        old = "x-1-cp313-cp313-manylinux2014_x86_64.whl"
        new = "x-1-cp313-cp313-manylinux_2_28_x86_64.whl"
        self.assertEqual(gen.pick([wheel(old), wheel(new)], "3.13")["filename"], new)

    def test_wheels_that_cannot_run_here_are_left_out(self) -> None:
        for name in ("x-1-cp313-cp313-musllinux_1_2_x86_64.whl",
                     "x-1-cp313-cp313-manylinux_2_17_aarch64.whl",
                     "x-1-cp313-cp313-win_amd64.whl",
                     "x-1-cp312-cp312-manylinux_2_17_x86_64.whl",   # another Python's ABI
                     "x-1-cp314-abi3-manylinux_2_17_x86_64.whl",     # a newer stable ABI
                     "x-1.tar.gz"):
            self.assertIsNone(gen.rank(name, "3.13"), name)
        sdist = {"filename": "x-1.tar.gz", "packagetype": "sdist", "url": "u", "digests": {"sha256": SHA}}
        self.assertIsNone(gen.pick([sdist], "3.13"))

    def test_a_platform_pure_wheel_beats_any(self) -> None:
        plat = "x-1-py3-none-manylinux_2_17_x86_64.whl"
        anyw = "x-1-py3-none-any.whl"
        self.assertEqual(gen.pick([wheel(anyw), wheel(plat)], "3.13")["filename"], plat)


class ResolveTests(unittest.TestCase):
    def test_shared_wheels_are_listed_once_and_compiled_ones_per_python(self) -> None:
        files = {
            "pure": [wheel("pure-1-py3-none-any.whl")],
            "fast": [wheel(f"fast-1-cp3{m}-cp3{m}-manylinux_2_17_x86_64.whl") for m in (12, 13, 14)],
        }
        common, own = gen.resolve([("pure", "1"), ("fast", "1")], ("3.12", "3.13", "3.14"),
                                  lambda name, _v: files[name])
        self.assertEqual([w["url"] for w in common], ["https://files.example/pure-1-py3-none-any.whl"])
        self.assertEqual(sorted(own), ["3.12", "3.13", "3.14"])
        self.assertTrue(own["3.13"][0]["url"].endswith("cp313-manylinux_2_17_x86_64.whl"))

    def test_a_python_without_a_wheel_for_some_pin_is_dropped(self) -> None:
        files = {"fast": [wheel(f"fast-1-cp3{m}-cp3{m}-manylinux_2_17_x86_64.whl") for m in (12, 13)]}
        _, own = gen.resolve([("fast", "1")], ("3.12", "3.13", "3.14"), lambda name, _v: files[name])
        self.assertEqual(sorted(own), ["3.12", "3.13"])

    def test_no_python_at_all_fails(self) -> None:
        with self.assertRaises(SystemExit):
            gen.resolve([("none", "1")], ("3.13",), lambda name, _v: [])


class RenderTests(unittest.TestCase):
    def test_nothing_unexpected_goes_into_nix(self) -> None:
        with self.assertRaises(SystemExit):
            gen._entry({"url": 'https://x/"; builtins.exec "rm', "sha256": SHA})
        with self.assertRaises(SystemExit):
            gen._entry({"url": "https://x/y.whl", "sha256": "not-a-hash"})
        with self.assertRaises(SystemExit):
            gen.render("@REPO@", repo="a/b ${x}", tag="v1", version="1")

    def test_both_files_are_filled_in(self) -> None:
        w = {"url": "https://github.com/o/r/releases/download/v9.9.9/pcbridge-9.9.9-py3-none-linux_x86_64.whl",
             "sha256": SHA}
        attrs = gen.release_attrs("9.9.9", w, [w], {"3.13": [w]})
        for name in ("package.nix", "latest.nix"):
            text = gen.render((SCRIPT.parent / name).read_text(encoding="utf-8"), repo="o/r", tag="v9.9.9",
                              version="9.9.9", release=attrs)
            self.assertNotRegex(text, r"@[A-Z]+@", name)
            self.assertIn("o/r", text)

    def test_main_writes_the_pinned_and_the_latest_file(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp)
            (dist / "pcbridge-9.9.9-py3-none-linux_x86_64.whl").write_bytes(b"wheel")
            (dist / "constraints.txt").write_text("fast==1\n", encoding="utf-8")
            files = [wheel(f"fast-1-cp3{m}-cp3{m}-manylinux_2_17_x86_64.whl") for m in (12, 13, 14)]
            with mock.patch.object(gen, "pypi_files", lambda name, version: files):
                gen.main(["--tag", "v9.9.9", "--dist", str(dist), "--repo", "o/r",
                          "--constraints", str(dist / "constraints.txt")])
            pinned = (dist / "pcbridge-v9.9.9.nix").read_text(encoding="utf-8")
            self.assertIn('version = "9.9.9";', pinned)
            self.assertIn("releases/download/v9.9.9/pcbridge-9.9.9-py3-none-linux_x86_64.whl", pinned)
            latest = (dist / "pcbridge.nix").read_text(encoding="utf-8")
            self.assertIn('repo = "o/r";', latest)
            if shutil.which("nix-instantiate"):
                for path in (dist / "pcbridge-v9.9.9.nix", dist / "pcbridge.nix"):
                    res = subprocess.run(["nix-instantiate", "--parse", str(path)], capture_output=True, text=True)
                    self.assertEqual(res.returncode, 0, res.stderr)


if __name__ == "__main__":
    unittest.main()
