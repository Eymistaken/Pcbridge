"""Frame ownership cannot silently revoke a newer process's grant."""

import os
from pathlib import Path
import signal
import tempfile
import time
import unittest
from unittest import mock

from pcbridge import oscompat
from pcbridge.desktop.errors import DesktopError, ErrorCode
from pcbridge.desktop.glowowner import FrameOwner
from pcbridge.desktop.lease import LeaseStore, LeaseToken
from tests.programs import read_calls, until, write_program


class FakeHelper:
    """Stands in for `pcbridge-native glow-watch`: a process that waits."""

    def __init__(self, directory: Path, body: str = "exec sleep 60") -> None:
        self.log = directory / "calls"
        self.binary = write_program(directory / "native", f"echo $$ >> {directory}/pids; {body}", self.log)
        self.pids = directory / "pids"

    def calls(self) -> list[list[str]]:
        return read_calls(self.log)

    def pid(self) -> int:
        until(self.pids.exists)
        return int(self.pids.read_text().split()[-1])

    def ended(self) -> bool:
        return until(lambda: not oscompat.pid_alive(self.pid()))


class FrameOwnerTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.directory = Path(self.temporary.name)
        self.store = LeaseStore(self.directory)
        self.programs = tempfile.TemporaryDirectory()
        self.helper = FakeHelper(Path(self.programs.name))
        self.owner = FrameOwner(self.directory, self.helper.binary)

    def tearDown(self):
        self.owner.close()
        self.temporary.cleanup()
        self.programs.cleanup()

    def grant(self):
        now = time.time()
        return self.store.grant(until=now + 60, reason="frame contract", granted=now, granted_by="test").token()

    def test_conditional_revoke_matches_exact_identity_and_never_repeats(self):
        first = self.grant()
        second = self.grant()
        self.assertFalse(self.store.revoke_if(first))
        self.assertEqual(self.store.snapshot().token(), second)
        self.assertFalse(self.store.revoke_if(LeaseToken(second.grant_id, second.revoke_epoch + 1)))
        self.assertTrue(self.store.revoke_if(second))
        self.assertFalse(self.store.revoke_if(second))
        self.assertIsNone(self.store.snapshot().token())
        self.assertEqual(self.store.snapshot().revoke_epoch, second.revoke_epoch + 1)

    def test_conditional_cleanup_can_retire_expiry_but_never_a_legacy_identity(self):
        token = self.grant()
        self.store.replace({**self.store.read(), "until": 0, "hard_until": 0})
        self.assertTrue(self.store.revoke_if(token))
        self.store.replace({"grant_id": "legacy", "until": time.time() + 60})
        self.assertFalse(self.store.revoke_if(LeaseToken("legacy", 0)))

    def test_start_failure_reaps_child_and_closes_only_its_own_lease(self):
        token = self.grant()
        FakeHelper(Path(self.programs.name), "exit 1")
        with self.assertRaises(DesktopError) as raised:
            self.owner.open(token, timeout=2)
        self.assertEqual(raised.exception.code, ErrorCode.BACKEND_UNAVAILABLE)
        self.assertIsNone(self.store.snapshot().token())

    def test_failed_old_start_preserves_replacement_identity(self):
        token = self.grant()
        replacement = []
        def replace(_token):
            if self.helper.pids.exists() and not replacement:
                replacement.append(self.grant())
        with mock.patch.object(FrameOwner, "health", side_effect=replace):
            with self.assertRaises(DesktopError) as raised:
                self.owner.open(token, timeout=3)
        self.assertEqual(raised.exception.code, ErrorCode.REVOKED)
        self.assertEqual(self.store.snapshot().token(), replacement[0])
        self.assertTrue(self.helper.ended())

    def test_frame_proof_precedes_success_and_death_retires_its_captured_lease(self):
        token = self.grant()
        exited = []
        owner = FrameOwner(self.directory, self.helper.binary, on_exit=exited.append)
        self.addCleanup(owner.close)
        with mock.patch.object(FrameOwner, "health", return_value={"ready": True}) as health:
            self.assertEqual(owner.open(token), {"ready": True})
            health.assert_called_with(token)
            self.assertTrue(until(self.helper.calls))
            # The owner resolves the directory.
            self.assertEqual(self.helper.calls()[0][1:], [
                "glow-watch", str(self.directory.resolve()), token.grant_id, str(token.revoke_epoch)])
            self.assertEqual(owner.open(token), {"ready": True})
            self.assertEqual(len(self.helper.calls()), 1)
            os.kill(self.helper.pid(), signal.SIGKILL)
            self.assertTrue(until(lambda: self.store.snapshot().token() is None))
            self.assertTrue(until(lambda: exited == [token]), exited)

    def test_delayed_open_and_close_cannot_disturb_a_newer_owner(self):
        token = self.grant()
        with mock.patch.object(FrameOwner, "health", return_value={"ready": True}):
            self.owner.open(token)
            self.assertTrue(until(self.helper.calls))
            replacement = self.grant()
            with self.assertRaises(DesktopError):
                self.owner.open(token)
            self.assertEqual(len(self.helper.calls()), 1)
            self.assertTrue(oscompat.pid_alive(self.helper.pid()))
            self.owner.close()
            self.assertTrue(self.helper.ended())
            self.assertEqual(self.store.snapshot().token(), replacement)

    def test_timeout_never_reports_an_invisible_grant(self):
        token = self.grant()
        with mock.patch.object(FrameOwner, "health", return_value=None):
            with self.assertRaises(DesktopError):
                self.owner.open(token, timeout=0.3)
        self.assertTrue(self.helper.ended())
        self.assertIsNone(self.store.snapshot().token())

    def test_interrupted_start_retires_lease_and_reaps_child(self):
        token = self.grant()
        def unreadable(_token):
            until(self.helper.pids.exists)
            raise OSError("the proof cannot be read")
        with mock.patch.object(FrameOwner, "health", side_effect=unreadable):
            with self.assertRaises(DesktopError):
                self.owner.open(token, timeout=0.3)
        self.assertTrue(self.helper.ended())
        self.assertIsNone(self.store.snapshot().token())

    def test_repeated_open_with_lost_proof_does_not_restart_the_old_grant(self):
        token = self.grant()
        with mock.patch.object(FrameOwner, "health", return_value={"ready": True}) as health:
            self.owner.open(token)
            self.assertTrue(until(self.helper.calls))
            health.return_value = None
            with self.assertRaises(DesktopError):
                self.owner.open(token)
            self.assertEqual(len(self.helper.calls()), 1)
        self.assertTrue(self.helper.ended())
        self.assertIsNone(self.store.snapshot().token())



if __name__ == "__main__":
    unittest.main()
