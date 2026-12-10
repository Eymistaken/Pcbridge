"""install.sh's one question before pcbridge has a Python: the arrow-key menu
on a terminal and the numbered prompt with TERM=dumb. A stub python3 that
is too old makes the script ask; "Quit" ends it before anything changes.
On NixOS it asks nothing: it builds the release's Nix file into a profile."""

from __future__ import annotations

import os
import pty
import select
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "install.sh"
UBUNTU_RELEASE = 'NAME="Ubuntu"\nID=ubuntu\nID_LIKE=debian\nVERSION_ID="24.04"\n'
NIXOS_RELEASE = 'NAME=NixOS\nID=nixos\nVERSION_ID="26.05"\n'


def stub_bin(tmp: Path) -> Path:
    """python3 reports 3.10 and fails the 3.12 check; the 3.12+ names fail too."""
    bin_ = tmp / "bin"
    bin_.mkdir()
    old = bin_ / "python3"
    old.write_text("#!/bin/sh\ncase \"$*\" in *python_version*) echo 3.10.12 ;; esac\nexit 1\n")
    old.chmod(0o755)
    for name in ("python3.12", "python3.13", "python3.14"):
        p = bin_ / name
        p.write_text("#!/bin/sh\nexit 1\n")
        p.chmod(0o755)
    return bin_


def run_in_pty(keys: list[bytes], term: str = "xterm-256color", timeout: float = 20.0) -> tuple[int, str]:
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        # This machine's PATH after the stubs (NixOS has no `id` in /usr/bin),
        # and Ubuntu's os-release whatever this machine is.
        (tmp / "os-release").write_text(UBUNTU_RELEASE)
        env = {"PATH": f"{stub_bin(tmp)}:{os.environ.get('PATH', '/usr/bin:/bin')}", "HOME": str(tmp),
               "TERM": term, "XDG_DATA_HOME": str(tmp / "data"), "LANG": "C.UTF-8",
               "PCBRIDGE_OS_RELEASE": str(tmp / "os-release")}
        pid, fd = pty.fork()
        if pid == 0:  # the child: the pty is its controlling terminal, so /dev/tty works
            os.chdir(tmp)
            os.execve("/bin/sh", ["sh", str(SCRIPT)], env)
        out = b""
        sent = 0
        end = time.monotonic() + timeout
        status = None
        while time.monotonic() < end:
            ready, _, _ = select.select([fd], [], [], 0.2)
            if ready:
                try:
                    chunk = os.read(fd, 4096)
                except OSError:
                    chunk = b""
                if not chunk:
                    break
                out += chunk
            prompt = b"enter confirm" if term != "dumb" else b"Choice [1]:"
            if sent < len(keys) and prompt in out:
                time.sleep(0.15)
                os.write(fd, keys[sent])
                sent += 1
            done, st = os.waitpid(pid, os.WNOHANG)
            if done:
                status = st
                break
        if status is None:
            try:
                _, status = os.waitpid(pid, 0)
            except ChildProcessError:
                status = 0
        os.close(fd)
        left = list(tmp.iterdir())
    code = os.waitstatus_to_exitcode(status) if status is not None else -1
    text = out.decode("utf-8", "replace")
    assert {p.name for p in left} <= {"bin", "data", "os-release"}, left
    return code, text


@unittest.skipUnless(sys.platform.startswith("linux") and Path("/bin/sh").exists(), "needs a POSIX shell")
@unittest.skipUnless(SCRIPT.is_file(), "install.sh is not next to the tests (a package's test copy)")
class InstallMenuTests(unittest.TestCase):
    def test_the_arrow_keys_move_and_enter_picks(self) -> None:
        code, text = run_in_pty([b"\x1b[B", b"\x1b[B", b"\r"])
        self.assertIn("Where should pcbridge's Python come from?", text)
        self.assertIn("Download a Python for pcbridge only, with uv (Recommended)", text)
        self.assertIn("> 3) Quit", text)
        self.assertIn("Nothing was changed.", text)
        self.assertEqual(code, 1)

    def test_a_number_key_picks_at_once(self) -> None:
        code, text = run_in_pty([b"3"])
        self.assertIn("Nothing was changed.", text)
        self.assertEqual(code, 1)

    def test_a_dumb_terminal_gets_the_numbered_prompt(self) -> None:
        code, text = run_in_pty([b"3\n"], term="dumb")
        self.assertIn("  1) Download a Python for pcbridge only, with uv (Recommended)", text)
        self.assertIn("  3) Quit", text)
        self.assertIn("Choice [1]:", text)
        self.assertNotIn("enter confirm", text)
        self.assertIn("Nothing was changed.", text)
        self.assertEqual(code, 1)


def run_with_uname(system: str, extra_env: dict[str, str] | None = None,
                   args: tuple[str, ...] = ()) -> tuple[int, str]:
    """install.sh with `uname -s` answering SYSTEM; stdin is not a terminal."""
    import subprocess

    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        bin_ = tmp / "bin"
        bin_.mkdir()
        uname = bin_ / "uname"
        uname.write_text(f"#!/bin/sh\necho '{system}'\n")
        uname.chmod(0o755)
        env = {"PATH": f"{bin_}:/usr/bin:/bin", "HOME": str(tmp),
               "XDG_DATA_HOME": str(tmp / "data"), "LANG": "C.UTF-8", **(extra_env or {})}
        proc = subprocess.run(["/bin/sh", str(SCRIPT), *args], cwd=tmp, env=env, stdin=subprocess.DEVNULL,
                              capture_output=True, text=True, timeout=30)
        left = {p.name for p in tmp.iterdir()}
    assert left == {"bin"}, left
    return proc.returncode, proc.stdout + proc.stderr


WINDOWS_COMMAND = "irm https://github.com/Eymistaken/Pcbridge/releases/latest/download/install.ps1 | iex"


@unittest.skipUnless(sys.platform.startswith("linux") and Path("/bin/sh").exists(), "needs a POSIX shell")
@unittest.skipUnless(SCRIPT.is_file(), "install.sh is not next to the tests (a package's test copy)")
class InstallPlatformTests(unittest.TestCase):
    """Run on Windows (Git Bash, MSYS2, Cygwin) or macOS, the script names the
    right installer and stops before it touches anything."""

    def test_windows_shells_get_the_powershell_command(self) -> None:
        for system in ("MINGW64_NT-10.0-26100", "MSYS_NT-10.0-26100", "CYGWIN_NT-10.0-26100"):
            with self.subTest(system=system):
                code, text = run_with_uname(system)
                self.assertEqual(code, 1, text)
                self.assertIn("this script installs pcbridge on Linux", text)
                self.assertIn(WINDOWS_COMMAND, text)
                self.assertNotIn("Python", text)

    def test_the_windows_os_variable_is_enough(self) -> None:
        code, text = run_with_uname("Linux", {"OS": "Windows_NT"})
        self.assertEqual(code, 1, text)
        self.assertIn(WINDOWS_COMMAND, text)

    def test_macos_is_refused(self) -> None:
        code, text = run_with_uname("Darwin")
        self.assertEqual(code, 1, text)
        self.assertIn("macOS is not supported", text)
        self.assertNotIn(WINDOWS_COMMAND, text)

    def test_linux_goes_on(self) -> None:
        # --help ends the script right after the check, before any download.
        code, text = run_with_uname("Linux", args=("--help",))
        self.assertEqual(code, 0, text)
        self.assertIn("Options:", text)
        self.assertNotIn("macOS is not supported", text)
        self.assertNotIn(WINDOWS_COMMAND, text)


def run_on_nixos(tmp: Path, args: tuple[str, ...], *, nixpkgs: bool = True,
                 python: bool = True) -> tuple[int, str]:
    """install.sh with NixOS's os-release and stub nix-env / nix-instantiate.

    The stub nix-env records its arguments and puts a stub pcbridge into the
    profile, which records the setup it was asked for.
    """
    import subprocess

    bin_ = tmp / "bin"
    bin_.mkdir()
    (bin_ / "nix-env").write_text(
        '#!/bin/sh\necho "$@" > "$HOME/nix-env.args"\nmkdir -p "$2/bin"\n'
        'printf \'#!/bin/sh\\necho "$*" > "$HOME/setup.args"\\n\' > "$2/bin/pcbridge"\n'
        'chmod +x "$2/bin/pcbridge"\n')
    (bin_ / "nix-instantiate").write_text(f"#!/bin/sh\nexit {0 if nixpkgs else 1}\n")
    if not python:
        for name in ("python3", "python3.12", "python3.13", "python3.14"):
            (bin_ / name).write_text("#!/bin/sh\nexit 1\n")
    for f in bin_.iterdir():
        f.chmod(0o755)
    (tmp / "os-release").write_text(NIXOS_RELEASE)
    env = {"PATH": f"{bin_}:{os.environ.get('PATH', '/usr/bin:/bin')}", "HOME": str(tmp),
           "XDG_DATA_HOME": str(tmp / "data"), "LANG": "C.UTF-8",
           "PCBRIDGE_OS_RELEASE": str(tmp / "os-release")}
    proc = subprocess.run(["/bin/sh", str(SCRIPT), *args], cwd=tmp, env=env, stdin=subprocess.DEVNULL,
                          capture_output=True, text=True, timeout=30)
    return proc.returncode, proc.stdout + proc.stderr


@unittest.skipUnless(sys.platform.startswith("linux") and Path("/bin/sh").exists(), "needs a POSIX shell")
@unittest.skipUnless(SCRIPT.is_file(), "install.sh is not next to the tests (a package's test copy)")
class InstallNixosTests(unittest.TestCase):
    def setUp(self) -> None:
        import hashlib

        self.dir = tempfile.TemporaryDirectory()
        self.tmp = Path(self.dir.name)
        rel = self.tmp / "release"
        rel.mkdir()
        self.pinned = rel / "pcbridge-v9.9.9.nix"
        self.pinned.write_text("{ ... }: null\n")
        digest = hashlib.sha256(self.pinned.read_bytes()).hexdigest()
        (rel / "sha256sums.txt").write_text(f"{digest}  pcbridge-v9.9.9.nix\n")

    def tearDown(self) -> None:
        self.dir.cleanup()

    def test_it_builds_the_checked_file_into_the_profile_then_runs_setup(self) -> None:
        code, text = run_on_nixos(self.tmp, ("--nix", str(self.pinned), "--yes"))
        self.assertEqual(code, 0, text)
        self.assertIn("sha256 ok: pcbridge-v9.9.9.nix", text)
        profile = self.tmp / "data" / "pcbridge" / "nix" / "profile"
        args = (self.tmp / "nix-env.args").read_text().split()
        self.assertEqual(args[:2], ["-p", str(profile)])
        self.assertEqual(args[2], "-f")
        self.assertEqual(args[4:], ["-i", "--argstr", "ocrLanguages", "eng"])
        # The file a later rebuild starts from, and the profile's own pcbridge ran setup.
        self.assertEqual((self.tmp / "data" / "pcbridge" / "nix" / "pcbridge.nix").read_text(),
                         self.pinned.read_text())
        self.assertEqual((self.tmp / "setup.args").read_text().strip(), "setup --yes")
        self.assertNotIn("uv", text)

    def test_a_file_that_does_not_match_its_checksum_is_not_built(self) -> None:
        self.pinned.write_text("{ ... }: builtins.abort \"changed\"\n")
        code, text = run_on_nixos(self.tmp, ("--nix", str(self.pinned), "--yes"))
        self.assertEqual(code, 1, text)
        self.assertIn("checksum mismatch", text)
        self.assertFalse((self.tmp / "nix-env.args").exists())

    def test_a_file_its_sums_do_not_list_is_not_built(self) -> None:
        (self.pinned.parent / "sha256sums.txt").write_text(f"{'0' * 64}  pcbridge-v1.0.0.nix\n")
        code, text = run_on_nixos(self.tmp, ("--nix", str(self.pinned), "--yes"))
        self.assertEqual(code, 1, text)
        self.assertIn("is not listed in", text)
        self.assertFalse((self.tmp / "nix-env.args").exists())

    def test_without_nixpkgs_it_says_what_to_set(self) -> None:
        code, text = run_on_nixos(self.tmp, ("--nix", str(self.pinned), "--yes"), nixpkgs=False)
        self.assertEqual(code, 1, text)
        self.assertIn("NIX_PATH=nixpkgs=flake:nixpkgs", text)
        self.assertFalse((self.tmp / "nix-env.args").exists())

    def test_a_checkout_without_python_is_sent_to_the_dev_shell(self) -> None:
        # Run from this checkout, so no release is downloaded; no Python 3.12+ here.
        code, text = run_on_nixos(self.tmp, ("--yes",), python=False)
        self.assertEqual(code, 1, text)
        self.assertIn("nix-shell packaging/nix/shell.nix", text)
        self.assertNotIn("uv", text.replace("venv", ""))


if __name__ == "__main__":
    unittest.main()
