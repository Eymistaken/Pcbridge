"""NixOS: the family, its hints, the Nix install kind and the configuration.nix step.

On NixOS pcbridge is built by Nix into a profile of its own, every hint is a
configuration.nix line instead of a package manager command, and /dev/uinput
comes from configuration.nix: setup shows the lines, waits for
`nixos-rebuild switch` and checks the result. Nothing here runs Nix, reads
/etc/nixos or touches /dev/uinput: those are replaced by fakes.
"""

from __future__ import annotations

import asyncio
import shutil
import subprocess
import sys
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from pcbridge import distro, nixos  # noqa: E402
from pcbridge.cli import install as inst  # noqa: E402
from pcbridge.cli import plan as planlib  # noqa: E402
from pcbridge.cli import setupflow  # noqa: E402
from pcbridge.desktop.session import KDE  # noqa: E402
from pcbridge.platforminfo import Platform  # noqa: E402
from tests.contracts import test_setup_screen as screen  # noqa: E402

NIXOS = 'NAME=NixOS\nID=nixos\nVERSION_ID="26.05"\nPRETTY_NAME="NixOS 26.05 (Yarara)"\n'


def nixos_platform(**kw) -> Platform:
    base = dict(arch="x86_64", distro_name="NixOS 26.05", distro_id="nixos", family=distro.NIXOS,
                package_manager="nix-env", session_type="wayland", desktop="KDE Plasma",
                desktop_kind=KDE, desktop_version="6.6.6", session_source="environment",
                glibc=(2, 42), language="tr")
    base.update(kw)
    return Platform(**base)


# What the Nix package brings: every program, PyGObject, the a11y bus of the
# system profile; tesseract with English only.
NIX = planlib.Probes(which=lambda name: f"/nix/store/x/bin/{name}", a11y_bus=lambda: True,
                     system_gi=lambda: True, library=lambda name: False, ocr_languages=lambda: {"eng"},
                     desktop_extras=lambda: True, own_venv=lambda: False,
                     native_fetchable=lambda: False, kind=lambda: "nix")


class FamilyTests(unittest.TestCase):
    def test_nixos_is_its_own_family(self) -> None:
        self.assertEqual(distro.detected_family(NIXOS), distro.NIXOS)
        self.assertEqual(distro.FAMILY_NAMES[distro.NIXOS], "NixOS")

    def test_hints_are_configuration_nix_lines(self) -> None:
        with mock.patch.object(inst, "install_kind", return_value="git"):
            hint = distro.install_command("tmux", "python3-gi", fam=distro.NIXOS)
        self.assertIn("/etc/nixos/configuration.nix", hint)
        self.assertIn("environment.systemPackages = with pkgs; [ tmux "
                      "(python3.withPackages (p: [ p.pygobject3 ])) ];", hint)
        self.assertIn("sudo nixos-rebuild switch", hint)
        self.assertNotIn("apt", hint)

    def test_an_ocr_language_outside_the_nix_install_is_a_tesseract_override(self) -> None:
        with mock.patch.object(inst, "install_kind", return_value="git"):
            hint = distro.install_command(raw=("tesseract-tur",), fam=distro.NIXOS)
        self.assertIn('(tesseract.override { enableLanguages = [ "eng" "tur" ]; })', hint)


class NixInstallTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())
        self.nix_file = self.tmp / "pcbridge.nix"
        self.nix_file.write_text("{ }: null\n")

    def patched(self, kind: str = "nix"):
        return mock.patch.multiple(
            nixos, nix_file=lambda: self.nix_file, profile=lambda: self.tmp / "profile",
            installed_ocr_languages=lambda: ["eng"])

    def test_an_ocr_language_rebuilds_the_profile_without_sudo(self) -> None:
        with self.patched(), mock.patch.object(inst, "install_kind", return_value="nix"):
            argv = nixos.install_argv(["tesseract-tur"])
            command = distro.install_command(raw=("tesseract-tur",), fam=distro.NIXOS)
        self.assertEqual(argv, ["nix-env", "-p", str(self.tmp / "profile"), "-f", str(self.nix_file), "-i",
                                "--argstr", "ocrLanguages", "eng+tur"])
        self.assertTrue(command.startswith("nix-env -p "))

    def test_anything_but_ocr_languages_is_not_rebuilt(self) -> None:
        with self.patched(), mock.patch.object(inst, "install_kind", return_value="nix"):
            self.assertIsNone(nixos.install_argv(["tmux"]))
            self.assertIsNone(nixos.install_argv([]))
        with self.patched(), mock.patch.object(inst, "install_kind", return_value="git"):
            self.assertIsNone(nixos.install_argv(["tesseract-tur"]))

    def test_the_plan_offers_the_locale_language_and_nothing_else(self) -> None:
        with self.patched(), mock.patch.object(inst, "install_kind", return_value="nix"):
            plan = planlib.build(nixos_platform(), probes=NIX)
            argv = plan.install_argv()
        self.assertEqual(plan.packages, [])
        [ocr] = plan.components
        self.assertEqual(ocr.packages, ["tesseract-tur"])
        self.assertEqual(argv[-2:], ["ocrLanguages", "eng+tur"])
        # No libpipewire on an X11 desktop either: the package links its own.
        x11 = planlib.build(nixos_platform(session_type="x11", desktop="Xfce", desktop_kind="xfce"), probes=NIX)
        self.assertNotIn("libpipewire", x11.needs)

    def test_a_checkout_on_nixos_is_told_about_configuration_nix(self) -> None:
        probes = replace(NIX, which=lambda name: None, kind=lambda: "git")
        lines: list[str] = []
        with mock.patch.object(inst, "install_kind", return_value="git"), \
                mock.patch.object(inst, "say", lines.append):
            plan = planlib.build(nixos_platform(), probes=probes)
            self.assertIsNone(plan.install_argv())
            planlib.show(plan)
        self.assertTrue(any(line.startswith("NixOS: add to /etc/nixos/configuration.nix") for line in lines),
                        lines)
        self.assertFalse(any("Debian" in line for line in lines))


class InstallKindTests(unittest.TestCase):
    def test_a_store_prefix_is_the_nix_kind(self) -> None:
        with mock.patch.object(sys, "prefix", "/nix/store/abc-python3-3.13-env"), \
                mock.patch.object(inst, "repo_root", return_value=None):
            self.assertEqual(inst.install_kind(), "nix")
            self.assertEqual(inst.launcher_path(), inst.LOCAL_BIN / "pcbridge")

    def test_launchers_and_units_point_into_the_profile_that_runs_this_build(self) -> None:
        tmp = Path(tempfile.mkdtemp())
        env = tmp / "store" / "env"
        (env / "bin").mkdir(parents=True)
        (env / "bin" / "pcbridge").write_text("#!/bin/sh\n")
        profile = tmp / "profile"
        (profile / "bin").mkdir(parents=True)
        (profile / "bin" / "pcbridge").symlink_to(env / "bin" / "pcbridge")
        with mock.patch.object(sys, "prefix", str(env)), mock.patch.object(nixos, "profile", lambda: profile), \
                mock.patch.object(inst, "install_kind", return_value="nix"):
            self.assertTrue(inst.nix_profile_runs_this())
            self.assertEqual(inst.bin_path("pcb-shot"), profile / "bin" / "pcb-shot")
            self.assertEqual(inst.unit_python(), str(profile / "libexec" / "pcbridge" / "python3"))
        # Another Nix build (a nix-shell, a system package): its own store paths.
        with mock.patch.object(sys, "prefix", str(tmp / "store" / "other")), \
                mock.patch.object(nixos, "profile", lambda: profile), \
                mock.patch.object(inst, "install_kind", return_value="nix"):
            self.assertFalse(inst.nix_profile_runs_this())
            self.assertEqual(inst.bin_path("pcbridge"), tmp / "store" / "other" / "bin" / "pcbridge")
            self.assertEqual(inst.unit_python(), sys.executable)


class UinputTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())

    def state(self, *, writable: bool, rule: bool, module: bool) -> tuple[bool, str]:
        if rule:
            (self.tmp / "rule").write_text("x")
        if module:
            (self.tmp / "module").mkdir(exist_ok=True)
        with mock.patch.object(nixos, "UINPUT_RULE", self.tmp / "rule"), \
                mock.patch.object(nixos, "UINPUT_MODULE", self.tmp / "module"), \
                mock.patch.object(nixos.os, "access", return_value=writable):
            return nixos.uinput_state()

    def test_each_missing_piece_is_named(self) -> None:
        ok, why = self.state(writable=False, rule=False, module=False)
        self.assertFalse(ok)
        self.assertIn("sudo nixos-rebuild switch", why)
        ok, why = self.state(writable=False, rule=True, module=False)
        self.assertIn("module is not loaded", why)
        ok, why = self.state(writable=False, rule=True, module=True)
        self.assertIn("log out and in again", why)
        self.assertEqual(self.state(writable=True, rule=True, module=True)[0], True)

    def test_the_snippet_is_the_uaccess_rule_of_the_packages(self) -> None:
        from pcbridge import assets

        rule = assets.asset_path("udev/60-pcbridge-uinput.rules").read_text()
        body = [line for line in rule.splitlines() if line.strip() and not line.startswith("#")]
        self.assertEqual(len(body), 1)
        self.assertIn(body[0].strip(), nixos.UINPUT_SNIPPET)
        self.assertIn(body[0].strip(), "\n".join(nixos.UINPUT_MODULE_LINES))
        self.assertIn('boot.kernelModules = [ "uinput" ];', nixos.UINPUT_SNIPPET)
        self.assertNotIn("\n", nixos.uinput_hint())

    def test_doctor_shows_the_lines_on_nixos(self) -> None:
        from pcbridge.cli import doctor

        with mock.patch.object(distro, "family", return_value=distro.NIXOS):
            self.assertEqual(doctor.udev_hint(), nixos.uinput_hint())
        with mock.patch.object(distro, "family", return_value=distro.DEBIAN):
            self.assertIn("/etc/udev/rules.d", doctor.udev_hint())


INSTALLER = """\
{ config, pkgs, ... }:

{
  imports =
    [ # Include the results of the hardware scan.
      ./hardware-configuration.nix
    ];

  boot.kernelModules = [ "kvm-amd" ];
}
"""


class ModuleTests(unittest.TestCase):
    """Where the module goes. Each accepted result was read by Nix once
    (`nix-instantiate --parse`); CI has no Nix."""

    def test_it_joins_the_imports_and_changes_nothing_else(self) -> None:
        new = nixos.with_uinput(INSTALLER)
        block = [line for line in new.splitlines() if line not in INSTALLER.splitlines()]
        self.assertEqual([line.strip() for line in block], [line.strip() for line in nixos.UINPUT_MODULE_LINES])
        self.assertEqual("\n".join(line for line in new.splitlines() if line not in block) + "\n", INSTALLER)
        self.assertLess(new.index("./hardware-configuration.nix"), new.index("({ pkgs, ... }: {"))
        self.assertEqual(nixos.with_uinput(new), new)                    # only once
        self.assertEqual(nixos.with_uinput(f"{{ pkgs, ... }}: {{\n{nixos.UINPUT_SNIPPET}\n}}"),
                         f"{{ pkgs, ... }}: {{\n{nixos.UINPUT_SNIPPET}\n}}")   # or by hand

    def test_the_shapes_a_configuration_takes(self) -> None:
        one_line = nixos.with_uinput("{ ... }: {\n  imports = [ ./h.nix ]; # note\n}\n")
        self.assertTrue(one_line.startswith("{ ... }: {\n  imports = [ ./h.nix\n    # Added by pcbridge"), one_line)
        self.assertIn("    })\n  ]; # note\n", one_line)
        # No imports of its own: the ones in a comment and in a nested set are not it.
        none = nixos.with_uinput("{ ... }:\n{\n  # imports = [ ];\n  a = { imports = [ ]; };\n}\n")
        self.assertIn("{\n  imports = [\n    # Added by pcbridge", none)
        self.assertIn("  a = { imports = [ ]; };", none)
        # let, with, strings that hold brackets, identifiers with quotes, CRLF.
        text = ("{ lib, ... }:\r\nlet a = ''x ''${ } ${\"}\"} ''' [''; b = foldl' \"\\\"{\" ''{''; in\r\n"
                "with lib; rec {\r\n  imports = [\r\n    ./h.nix # ]\r\n  ];\r\n}\r\n")
        new = nixos.with_uinput(text)
        self.assertIn("    ./h.nix # ]\r\n    # Added by pcbridge", new)
        self.assertEqual(new.count("\n"), new.count("\r\n"))

    def test_what_it_does_not_understand_is_left_to_the_person(self) -> None:
        for text in ("{ ... }: { } // { }", "{ lib, ... }: lib.mkMerge [ { } ]", "{ ... }: { imports = x; }",
                     "{ a = \"x; }", "{ a = [ }", "", "/* {"):
            with self.subTest(text=text), self.assertRaises(nixos.ConfigError):
                nixos.with_uinput(text)


class AddTests(unittest.TestCase):
    """`add_uinput` with stand-ins for Nix and sudo; the shell script is the real one."""

    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, ignore_errors=True)
        self.etc, self.rule, stubs = self.tmp / "etc", self.tmp / "rule", self.tmp / "bin"
        self.etc.mkdir()
        stubs.mkdir()
        self.config = self.etc / "configuration.nix"
        self.config.write_text(INSTALLER)
        self.version = "26.05.16219.d2459b10f99a (Yarara)"
        self.rebuild = f"touch {self.rule}"
        self.stubs = stubs
        self.backup = inst.Backup(root=self.tmp / "state" / "backup-1")
        for patch in (mock.patch.object(nixos, "CONFIGURATION", str(self.config)),
                      mock.patch.object(nixos, "UINPUT_RULE", self.rule),
                      mock.patch.object(nixos, "uinput_state", lambda: (self.rule.exists(), "the state")),
                      mock.patch.object(planlib, "run_sudo", self.sudo),
                      mock.patch.dict("os.environ", PATH=f"{stubs}:/run/current-system/sw/bin:/usr/bin:/bin")):
            patch.start()
            self.addCleanup(patch.stop)
        nixos.os.environ.pop("NIXOS_CONFIG", None)

    def sudo(self, argv: list[str]) -> bool:
        self.assertEqual(argv[:3], ["sudo", "sh", "-c"])
        return subprocess.run(argv[1:], check=False).returncode == 0

    def add(self, parse: str = "exit 0") -> tuple[bool, str]:
        for name, body in (("udevadm", f"echo $* > {self.tmp}/udevadm"), ("nixos-version", f"echo '{self.version}'"),
                           ("nixos-rebuild", self.rebuild),
                           ("nix-instantiate", f'[ "$1" = --parse ] || exit 1; {parse}')):
            (self.stubs / name).write_text(f"#!/bin/sh\n{body}\n")
            (self.stubs / name).chmod(0o755)
        return nixos.add_uinput(self.backup)

    def test_it_backs_up_in_its_own_folder_adds_and_rebuilds(self) -> None:
        self.assertEqual(self.add(), (True, "the state"))
        self.assertEqual(self.config.read_text(), nixos.with_uinput(INSTALLER))
        self.assertIn("--name-match=uinput", (self.tmp / "udevadm").read_text())    # it may be loaded already
        self.assertEqual([p.name for p in self.etc.iterdir()], ["configuration.nix"])
        (kind, original, saved), = self.backup.entries
        self.assertEqual((kind, original, Path(saved).parent), ("nixos", str(self.config), self.backup.root))
        self.assertEqual(Path(saved).read_text(), INSTALLER)
        self.assertEqual(self.backup.root.stat().st_mode & 0o777, 0o700)
        undo = self.backup.write_rollback()
        self.assertIn(f"sudo cp '{saved}' '{self.config}' && sudo nixos-rebuild switch", undo.read_text())
        self.assertNotIn("systemctl", undo.read_text())

    def test_a_failed_rebuild_puts_the_old_file_back(self) -> None:
        # `true`: it built, but this system does not use the file.
        for self.rebuild in ("exit 1", "true"):
            ok, why = self.add()
            self.assertFalse(ok)
            self.assertIn("is as it was", why)
            self.assertEqual((self.config.read_text(), self.backup.entries), (INSTALLER, []))

    def test_a_switch_that_took_effect_keeps_the_file_whatever_it_returns(self) -> None:
        self.rebuild += "; exit 4"          # some unit did not start
        self.assertEqual(self.add(), (True, "the state"))
        self.assertEqual(self.config.read_text(), nixos.with_uinput(INSTALLER))

    def test_an_edit_made_while_sudo_waited_is_kept(self) -> None:
        def late(argv: list[str]) -> bool:
            self.config.write_text(INSTALLER + "# mine\n")
            return self.sudo(argv)

        with mock.patch.object(planlib, "run_sudo", late):
            ok, why = self.add()
        self.assertFalse(ok)
        self.assertIn("changed in the meantime", why)
        self.assertEqual((self.config.read_text(), self.backup.entries), (INSTALLER + "# mine\n", []))

    def test_nothing_is_touched_where_a_person_has_to_do_it(self) -> None:
        def refused(words: str, **kw) -> None:
            ok, why = self.add(**kw)
            self.assertFalse(ok)
            self.assertIn(words, why)
            self.assertEqual(self.config.read_text(), before)
            self.assertFalse(self.backup.root.exists())

        self.rebuild = "echo must not run >&2; exit 9"
        before = INSTALLER
        refused("Nix cannot read the result. error: x", parse="echo 'error: x' >&2; exit 1")
        # A flake, a pinned source, no answer: /etc/nixos may be a leftover there.
        for self.version in ("26.05.20261218.5d67bbb (Yarara)", "26.05pre-git (Yarara)", ""):
            refused("does not seem to be built from")
        self.version = "26.05.16219.d2459b10f99a"
        with mock.patch.dict("os.environ", NIXOS_CONFIG="/home/u/other.nix"):
            refused("built from /home/u/other.nix")
        before = "{ ... }: { imports = x; }"
        self.config.write_text(before)
        refused("not a plain list")

    def test_doctor_fix_asks_first(self) -> None:
        from pcbridge.cli import doctor

        for answer, called in (("n", False), ("", True)):
            with mock.patch.object(distro, "family", return_value=distro.NIXOS), \
                    mock.patch.object(setupflow, "nixos_config_reason", return_value=""), \
                    mock.patch.object(planlib, "interactive", return_value=True), \
                    mock.patch.object(planlib, "_read_tty", return_value=answer), \
                    mock.patch.object(inst, "_emit", return_value=True), \
                    mock.patch.object(nixos, "add_uinput", return_value=(True, "ok")) as add:
                doctor.offer_uinput()
            self.assertEqual(add.called, called, answer)


class SetupStepTests(unittest.TestCase):
    def setUp(self) -> None:
        # A machine where a person has to add the lines, unless a test says otherwise.
        self.reason = "this system is built from a flake"
        # The rule is not there: this computer may have pcbridge's own.
        for patch in (mock.patch.object(setupflow, "nixos_config_reason", lambda: self.reason),
                      mock.patch.object(nixos, "UINPUT_RULE", Path("/nowhere/pcbridge-uinput.rules"))):
            patch.start()
            self.addCleanup(patch.stop)

    def context(self) -> setupflow.Context:
        ctx = screen.context()
        found = nixos_platform(desktop="GNOME", desktop_kind="gnome")
        return replace(ctx, found=found, plan=replace(ctx.plan, platform=found, family=distro.NIXOS))

    def outcome(self) -> setupflow.Outcome:
        return setupflow.Outcome(ready=True, tools=40, want=40, notes=[nixos.uinput_hint(), "other"],
                                 clients=[], rollback=None, path_fix=None, nixos_config=nixos.UINPUT_SNIPPET)

    def test_only_nixos_with_desktop_control_and_no_uinput_needs_it(self) -> None:
        with mock.patch.object(nixos, "uinput_state", return_value=(False, "missing")):
            self.assertTrue(setupflow.needs_nixos_config(nixos_platform()))
            self.assertFalse(setupflow.needs_nixos_config(nixos_platform(session_type="", desktop="",
                                                                         desktop_kind="unknown")))
            self.assertFalse(setupflow.needs_nixos_config(screen.platform()))
        with mock.patch.object(nixos, "uinput_state", return_value=(True, "ok")):
            self.assertFalse(setupflow.needs_nixos_config(nixos_platform()))

    def test_the_check_clears_the_note_once_it_took_effect(self) -> None:
        ctx, outcome = self.context(), self.outcome()
        with mock.patch.object(nixos, "uinput_state", return_value=(False, "the udev rule is not active yet")):
            self.assertEqual(setupflow.nixos_config_check(ctx, outcome), (False, "the udev rule is not active yet"))
        self.assertTrue(outcome.nixos_config)
        with mock.patch.object(nixos, "uinput_state", return_value=(True, "/dev/uinput is writable")):
            self.assertTrue(setupflow.nixos_config_check(ctx, outcome)[0])
        self.assertEqual(outcome.nixos_config, "")
        self.assertEqual(outcome.notes, ["other"])

    def test_the_printed_setup_waits_and_checks_again(self) -> None:
        ctx, outcome = self.context(), self.outcome()
        lines: list[str] = []
        answers = iter(["", ""])
        states = iter([(False, "the udev rule is not active yet"), (True, "/dev/uinput is writable")])
        with mock.patch("builtins.input", lambda _prompt: next(answers)), \
                mock.patch.object(nixos, "uinput_state", lambda: next(states)), \
                mock.patch.object(inst, "_emit", lambda kind, msg: lines.append(msg) or True):
            setupflow._nixos_config_plain(ctx, outcome)
        text = "\n".join(lines)
        self.assertIn('boot.kernelModules = [ "uinput" ];', text)
        self.assertIn("sudo nixos-rebuild switch", text)
        self.assertIn("the udev rule is not active yet", text)
        self.assertEqual(outcome.nixos_config, "")

    def test_the_screen_shows_the_lines_and_moves_on_once_they_work(self) -> None:
        ctx = self.context()

        class Fake(screen.FakeInstall):
            def __call__(self, ctx, install_now, clients):
                out = super().__call__(ctx, install_now, clients)
                return replace(out, nixos_config=nixos.UINPUT_SNIPPET, notes=[nixos.uinput_hint()])

        states = iter([(False, "missing"), (False, "the udev rule is not active yet"),
                       (True, "/dev/uinput is writable by this user")])

        async def body(app, pilot):
            self.assertIn("nixos", app.steps)
            await pilot.press("enter", "enter", "enter", "enter")
            await screen.settle(app, pilot)
            await pilot.press("enter")
            await screen.settle(app, pilot)
            text = screen.flat(app)
            self.assertIn("configuration.nix · step 6 of 7", text)
            self.assertIn('boot.kernelModules = [ "uinput" ];', text)
            await pilot.press("enter")
            await screen.settle(app, pilot)
            self.assertIn("✕ The udev rule is not active yet.", screen.flat(app))
            await pilot.press("enter")
            await screen.settle(app, pilot)
            self.assertIn("✓ /dev/uinput is writable by this user", screen.flat(app))
            await pilot.press("enter")
            await screen.settle(app, pilot)
            self.assertEqual(screen.step(app), "done")

        with mock.patch.object(nixos, "uinput_state", lambda: next(states)):
            screen.run(body, ctx=ctx, fake=Fake())

    def test_the_printed_setup_adds_them_after_a_yes(self) -> None:
        self.reason = ""
        ctx, outcome = self.context(), self.outcome()
        with mock.patch("builtins.input", return_value=""), \
                mock.patch.object(nixos, "add_uinput", return_value=(True, "/dev/uinput is writable")), \
                mock.patch.object(nixos, "uinput_state", return_value=(True, "/dev/uinput is writable")), \
                mock.patch.object(inst, "_emit", return_value=True):
            setupflow._nixos_config_plain(ctx, outcome)
        self.assertEqual((outcome.nixos_config, outcome.notes), ("", ["other"]))

    def test_the_screen_adds_them_and_falls_back_to_by_hand(self) -> None:
        self.reason = ""
        ctx = self.context()
        results = iter([(False, "the rebuild did not finish"), (True, "/dev/uinput is writable by this user")])

        class Fake(screen.FakeInstall):
            def __call__(self, ctx, install_now, clients):
                out = super().__call__(ctx, install_now, clients)
                return replace(out, nixos_config=nixos.UINPUT_SNIPPET, notes=[nixos.uinput_hint()])

        def add(ctx, outcome):
            inst._emit("out", "building the system configuration...")
            return next(results)

        def page(want_add: bool):
            async def body(app, pilot):
                await pilot.press("enter", "enter", "enter", "enter")
                await screen.settle(app, pilot)
                await pilot.press("enter")
                await screen.settle(app, pilot)
                self.assertIn("Add them for me", screen.flat(app))
                await pilot.press("enter")
                await screen.settle(app, pilot)
                text = screen.flat(app)
                if want_add:
                    self.assertIn("✓ /dev/uinput is writable by this user", text)
                    self.assertIn("⏎ continue", text)
                else:
                    self.assertIn("✕ The rebuild did not finish.", text)
                    self.assertEqual(text.lower().count("the rebuild did not finish"), 1)
                    self.assertIn("By hand: add them", text)
                    self.assertNotIn("Add them for me", text)
                    self.assertIn("⏎ check", text)
            return body

        with mock.patch.object(setupflow, "nixos_config_add", add), \
                mock.patch.object(nixos, "uinput_state", return_value=(False, "missing")):
            screen.run(page(False), ctx=ctx, fake=Fake())
            screen.run(page(True), ctx=ctx, fake=Fake())

    def test_skip_leaves_the_note(self) -> None:
        ctx = self.context()

        class Fake(screen.FakeInstall):
            def __call__(self, ctx, install_now, clients):
                out = super().__call__(ctx, install_now, clients)
                return replace(out, nixos_config=nixos.UINPUT_SNIPPET, notes=[nixos.uinput_hint()])

        async def body(app, pilot):
            await pilot.press("enter", "enter", "enter", "enter")
            await screen.settle(app, pilot)
            await pilot.press("enter")
            await screen.settle(app, pilot)
            await pilot.press("s")
            await screen.settle(app, pilot)
            self.assertIn("Skipped.", screen.flat(app))
            self.assertEqual(app.outcome.notes, [nixos.uinput_hint()])

        with mock.patch.object(nixos, "uinput_state", return_value=(False, "missing")):
            screen.run(body, ctx=ctx, fake=Fake())


if __name__ == "__main__":
    unittest.main()
