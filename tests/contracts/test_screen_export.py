#!/usr/bin/env python3
"""MP4 exports (stage V4 of the recording plan): `screen_frames(mode='export')`.

The plan (track, crop, size, range, room), the encoder detection, the job
that runs the pipeline, the answer with its file, link and embedded video,
and every refusal. A fake helper and a fake ffmpeg (small Python scripts)
stand in for `pcbridge-native export-frames` and the encoder, so no screen
is read and no real video is encoded; `export-frames` itself is tested in
Rust (`recorder::export`).
"""

from __future__ import annotations

import asyncio
import base64
import json
import os
import stat
import sys
import tempfile
import textwrap
import time
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from fastmcp import FastMCP  # noqa: E402

from pcbridge import tools as toolslib  # noqa: E402
from pcbridge.config import EXPORT_ENCODERS  # noqa: E402
from pcbridge.desktop import compositor as compositorlib  # noqa: E402
from pcbridge.desktop import export as exportlib  # noqa: E402
from pcbridge.desktop import monitors as monitorslib  # noqa: E402
from pcbridge.desktop.backends import rust as rustbackend  # noqa: E402
from pcbridge.desktop.runtime import create_runtime  # noqa: E402
from pcbridge.jobs import JobManager  # noqa: E402
from pcbridge.shots import ShotStore  # noqa: E402
from tests.contracts.test_screen_frames import FakeFramesShare  # noqa: E402
from tests.contracts.test_screen_record import (  # noqa: E402
    GNOME,
    MONITORS,
    Gate,
    RecordingCapture,
    error_code,
    make_config,
    text,
    write_recording,
)


def script(path: Path, body: str) -> str:
    path.write_text(f"#!{sys.executable}\n" + textwrap.dedent(body), encoding="utf-8")
    path.chmod(0o755)
    return str(path)


FAKE_HELPER = """
import json, sys
# export-frames <dir> <track> <fps> <start> <end>
_, _, directory, track, fps, start, end = sys.argv
log = open(directory + "/helper-argv.json", "w")
json.dump(sys.argv[2:], log)
log.close()
pictures = int((float(end) - float(start)) * int(fps) // 1000) + 1
try:
    for _ in range(pictures):
        sys.stdout.buffer.write(b"\\x00" * 12)
    sys.stdout.flush()
except BrokenPipeError:
    pass
sys.stderr.write(json.dumps({"pictures": pictures, "planned": pictures, "decoded": 4,
                             "stopped_early": False, "width": 1920, "height": 1080}) + "\\n")
"""

FAKE_FFMPEG = """
import json, os, sys
args = sys.argv[1:]
if args[:2] == ["-hide_banner", "-encoders"]:
    print(" V....D libx264              libx264 H.264")
    print(" V....D h264_nvenc           NVIDIA NVENC H.264 encoder")
    sys.exit(0)
if "-f" in args and args[-1] == "-" and "null" in args:  # a probe
    codec = args[args.index("-c:v") + 1]
    sys.exit(0 if codec == os.environ.get("FAKE_WORKING", "libx264") else 1)
out = args[-1]
with open(os.path.join(os.path.dirname(out), "ffmpeg-argv.json"), "w") as log:
    json.dump(args, log)
data = sys.stdin.buffer.read()
if os.environ.get("FAKE_FFMPEG_SLEEP"):
    import time
    time.sleep(float(os.environ["FAKE_FFMPEG_SLEEP"]))
if os.environ.get("FAKE_FFMPEG_FAIL"):
    sys.stderr.write("[libx264 @ 0x1] something broke\\n")
    sys.exit(1)
with open(out, "wb") as handle:
    handle.write(b"MP4" + data[:64] + b"x" * int(os.environ.get("FAKE_FFMPEG_BYTES", "100")))
"""


class Harness:
    def __init__(self, root: Path, *, transport: str = "stdio", **desktop) -> None:
        self.root = root
        self.cfg = make_config(root)
        for key, value in desktop.items():
            setattr(self.cfg.desktop, key, value)
        bin_dir = root / "bin"
        bin_dir.mkdir()
        self.helper = script(bin_dir / "pcbridge-native", FAKE_HELPER)
        self.ffmpeg = script(bin_dir / "ffmpeg", FAKE_FFMPEG)
        self.share = FakeFramesShare(root)
        self.gate = Gate(True)
        self.jobs = JobManager(self.cfg.jobs_dir)
        mcp = FastMCP("export")
        capture = RecordingCapture(self.cfg, self.share)
        with mock.patch.object(toolslib.safetylib, "SafetyGate", Gate):
            runtime = create_runtime(self.cfg, gate=self.gate, capture_provider=capture)
            toolslib.register(mcp, self.cfg, self.jobs, ShotStore(self.cfg),
                              transport=transport, runtime=runtime)
        self.tool = asyncio.run(mcp.get_tool("screen_frames")).fn
        exportlib._cache.clear()
        self.ffmpeg_path: str | None = self.ffmpeg

    def __call__(self, **kwargs):
        exportlib._cache.clear()
        found = exportlib.detect("auto", ffmpeg=self.ffmpeg_path) if self.ffmpeg_path else \
            exportlib.Detection(ffmpeg=None)
        with mock.patch.object(compositorlib, "current", return_value=GNOME), \
                mock.patch.object(monitorslib, "list_monitors", return_value=MONITORS), \
                mock.patch.object(rustbackend, "native_binary", return_value=Path(self.helper)), \
                mock.patch.object(exportlib, "detect", return_value=found):
            return self.tool(**kwargs)

    def exports(self) -> list[dict]:
        return [fields for event, fields in self.gate.audits
                if event.startswith("screen_frames_export")]


def blocks_of(result) -> list:
    return result if isinstance(result, list) else result.content


class PlanTests(unittest.TestCase):
    def test_the_encoders_of_the_setting_are_the_ones_tried(self) -> None:
        self.assertEqual(EXPORT_ENCODERS, ("auto", *exportlib.ORDER))

    def test_a_picture_is_scaled_down_to_1080p_and_kept_even(self) -> None:
        self.assertEqual(exportlib.out_size(1920, 1080), (1920, 1080))
        self.assertEqual(exportlib.out_size(3840, 2160), (1920, 1080))
        self.assertEqual(exportlib.out_size(301, 157), (300, 156))
        self.assertEqual(exportlib.out_size(1, 1), (2, 2))
        self.assertEqual(exportlib.out_size(2560, 1440), (1920, 1080))

    def test_the_track_is_the_named_monitor_the_only_one_or_the_busiest(self) -> None:
        tracks = [{"track": 0, "monitor": 1}, {"track": 1, "monitor": 2}]
        index = [{"track": 1, "pixels": 5}, {"track": 1, "pixels": 9},
                 {"track": 0, "pixels": 3}, {"track": 0, "pixels": 0},
                 {"track": 0, "pixels": 100, "first": True}]
        self.assertEqual(exportlib.choose_track(tracks, index, 1)[:2], (0, 1))
        track, monitor, why = exportlib.choose_track(tracks, index, None)
        self.assertEqual((track, monitor), (1, 2))
        self.assertIn("most changed", why)
        self.assertIn("monitor 1", why)
        self.assertEqual(exportlib.choose_track(tracks[:1], [], None)[:2], (0, 1))
        with self.assertRaisesRegex(exportlib.ExportError, "monitor 3 is not"):
            exportlib.choose_track(tracks, index, 3)

    def test_a_recording_ends_at_its_length_a_clip_at_its_last_frame(self) -> None:
        index = [{"track": 0, "ms": 100.0}, {"track": 0, "ms": 4000.0}, {"track": 1, "ms": 9000.0}]
        summary = {"started_wall_ms": 1000, "ended_wall_ms": 6000}
        self.assertEqual(exportlib.default_end_ms(summary, index, 0), 5000.0)
        self.assertEqual(exportlib.default_end_ms({}, index, 0), 4000.0)
        self.assertEqual(exportlib.default_end_ms({**summary, "kind": "clip"}, index, 0), 4000.0)

    def test_the_room_is_the_smallest_of_the_three_limits(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            cfg = make_config(Path(raw))
            cfg.desktop.export_max_mb = 100
            cfg.desktop.recording_total_max_mb = 1000
            cfg.desktop.recording_min_free_mb = 500
            mb = 1 << 20
            self.assertEqual(exportlib.room_bytes(cfg, 0, None), 100 * mb)
            self.assertEqual(exportlib.room_bytes(cfg, 950 * mb, None), 50 * mb)
            self.assertEqual(exportlib.room_bytes(cfg, 0, 520 * mb), 20 * mb)
            self.assertEqual(exportlib.room_bytes(cfg, 0, 100 * mb), 0)

    def plan(self, **changes) -> exportlib.Plan:
        values = dict(recording="rec-1-0001", directory="/r", track=0, monitor=1,
                      start_ms=0.0, end_ms=2000.0, fps=30, source_size=(1920, 1080),
                      crop=None, size=(1920, 1080), encoder="libx264", device="",
                      max_bytes=1 << 30, helper="/h", ffmpeg="/f")
        values.update(changes)
        return exportlib.Plan(**values)

    def test_the_same_request_has_the_same_key_and_survives_json(self) -> None:
        plan = self.plan(crop=(10, 20, 330, 260), size=(320, 240))
        again = exportlib.Plan.from_json(plan.to_json())
        self.assertEqual(again, plan)
        self.assertEqual(again.key, plan.key)
        self.assertNotEqual(self.plan(fps=60).key, plan.key)
        self.assertEqual(plan.pictures, 61)
        self.assertEqual(plan.output.name, f"export-{plan.key}.mp4")

    def test_ffmpeg_reads_whole_pictures_and_crops_scales_and_limits(self) -> None:
        plan = self.plan(source_size=(3840, 2160), crop=(100, 50, 1100, 650), size=(1000, 600),
                         max_bytes=12345)
        argv = exportlib.ffmpeg_argv(plan, Path("/out.mp4"))
        self.assertEqual(argv[argv.index("-s") + 1], "3840x2160")
        self.assertEqual(argv[argv.index("-vf") + 1], "crop=1000:600:100:50,format=yuv420p")
        self.assertEqual(argv[argv.index("-fs") + 1], "12345")
        self.assertEqual(argv[argv.index("-framerate") + 1], "30")
        self.assertIn("+faststart", argv)
        self.assertEqual(argv[-1], "/out.mp4")
        scaled = exportlib.ffmpeg_argv(self.plan(source_size=(3840, 2160), size=(1920, 1080)),
                                       Path("/o"))
        self.assertIn("scale=1920:1080:flags=lanczos", scaled[scaled.index("-vf") + 1])
        vaapi = exportlib.ffmpeg_argv(self.plan(encoder="h264_vaapi",
                                                device="/dev/dri/renderD128"), Path("/o"))
        self.assertEqual(vaapi[vaapi.index("-vaapi_device") + 1], "/dev/dri/renderD128")
        self.assertLess(vaapi.index("-vaapi_device"), vaapi.index("-i"))
        self.assertIn("hwupload", vaapi[vaapi.index("-vf") + 1])
        helper = exportlib.helper_argv(self.plan(start_ms=1.5))
        self.assertEqual(helper, ["/h", "export-frames", "/r", "0", "30", "1.500", "2000.000"])


class DetectionTests(unittest.TestCase):
    def setUp(self) -> None:
        self.raw = tempfile.TemporaryDirectory()
        self.ffmpeg = script(Path(self.raw.name) / "ffmpeg", FAKE_FFMPEG)
        exportlib._cache.clear()

    def tearDown(self) -> None:
        self.raw.cleanup()
        exportlib._cache.clear()

    def test_listed_is_not_enough_each_encoder_is_tried(self) -> None:
        with mock.patch.dict(os.environ, {"FAKE_WORKING": "h264_nvenc"}):
            found = exportlib.detect_every(self.ffmpeg)
        self.assertEqual(found.listed, ["libx264", "h264_nvenc"])
        self.assertEqual(found.chosen, "h264_nvenc")
        self.assertIn("libx264", found.failed)
        self.assertEqual(found.failed["h264_vaapi"], "not in this ffmpeg")
        self.assertIsNone(found.problem())

    def test_auto_takes_the_first_that_works_and_is_cached(self) -> None:
        first = exportlib.detect("auto", ffmpeg=self.ffmpeg)
        self.assertEqual(first.chosen, "libx264")
        self.assertIs(exportlib.detect("auto", ffmpeg=self.ffmpeg), first)
        self.assertIsNot(exportlib.detect("auto", ffmpeg=self.ffmpeg, refresh=True), first)

    def test_a_named_encoder_that_fails_is_a_problem_that_says_so(self) -> None:
        found = exportlib.detect("h264_nvenc", ffmpeg=self.ffmpeg)
        self.assertIsNone(found.chosen)
        self.assertIn("export_encoder", found.problem())
        missing = exportlib.detect("h264_vaapi", ffmpeg=self.ffmpeg)
        self.assertIn("not in this ffmpeg", missing.problem())

    def test_without_ffmpeg_the_problem_names_it(self) -> None:
        self.assertIn("ffmpeg is not installed", exportlib.Detection(ffmpeg=None).problem())
        self.assertIn("ffmpeg", exportlib.install_hint())


class DoctorTests(unittest.TestCase):
    def checks(self, ffmpeg: str | None, setting: str = "auto") -> list:
        from types import SimpleNamespace

        from pcbridge.cli import doctor

        run = doctor.Doctor()
        with mock.patch.object(exportlib.shutil, "which", return_value=ffmpeg):
            run.export_encoder("recordings",
                               SimpleNamespace(desktop=SimpleNamespace(export_encoder=setting)))
        return run.checks

    def test_doctor_says_what_to_install_and_which_encoder_works(self) -> None:
        missing = self.checks(None)
        self.assertEqual(missing[0].status, "warn")
        self.assertIn("ffmpeg is not installed", missing[0].detail)
        self.assertIn("ffmpeg", missing[0].fix)
        with tempfile.TemporaryDirectory() as raw:
            ffmpeg = script(Path(raw) / "ffmpeg", FAKE_FFMPEG)
            works = self.checks(ffmpeg)
            self.assertEqual(works[0].status, "ok")
            self.assertTrue(works[0].detail.startswith("libx264"))
            self.assertIn("h264_nvenc", works[0].detail)  # tried, and why it failed
            named = self.checks(ffmpeg, "h264_nvenc")
            self.assertEqual(named[0].status, "warn")
            self.assertIn("export_encoder", named[0].detail)


class ExportToolTests(unittest.TestCase):
    def setUp(self) -> None:
        self.raw = tempfile.TemporaryDirectory()
        self.root = Path(self.raw.name)
        self.run = Harness(self.root)
        self.directory = write_recording(self.root, "rec-1-0001")

    def tearDown(self) -> None:
        self.raw.cleanup()
        exportlib._cache.clear()

    def argv(self, name: str) -> list[str]:
        return json.loads((self.directory / name).read_text())

    def test_without_ffmpeg_it_is_refused_with_what_to_install(self) -> None:
        self.run.ffmpeg_path = None
        result = self.run(source="rec-1-0001", mode="export")
        self.assertEqual(error_code(result), "DEPENDENCY_MISSING")
        self.assertIn("ffmpeg is not installed", text(result))
        self.assertIn("install", text(result))
        self.assertEqual(list(self.directory.glob("export-*")), [])

    def test_an_export_writes_a_private_mp4_next_to_the_recording(self) -> None:
        result = self.run(source="rec-1-0001", mode="export")
        out = text(result)
        mp4s = list(self.directory.glob("export-*.mp4"))
        self.assertEqual(len(mp4s), 1, out)
        self.assertIn(str(mp4s[0]), out)
        for made in self.directory.glob("export-*"):
            self.assertEqual(stat.S_IMODE(made.stat().st_mode), 0o600, made.name)
        self.assertTrue(mp4s[0].read_bytes().startswith(b"MP4"))
        self.assertIn("libx264", out)
        self.assertIn("4:2:0", out)
        # The busiest monitor (two changed frames on monitor 1), the whole
        # recording (10 s), 30 fps.
        self.assertEqual(self.argv("helper-argv.json"),
                         [str(self.directory), "0", "30", "0.000", "10000.000"])
        self.assertIn("monitor 1, where most changed", out)
        # stdio has no HTTP server, so there is no link, and it says why.
        self.assertIn("runs over stdio", out)
        # The audit says what and how big, never the content.
        done = [a for a in self.run.exports() if a.get("result") == "done"]
        self.assertEqual(len(done), 1)
        self.assertEqual(done[0]["id"], "rec-1-0001")
        self.assertNotIn("blob", json.dumps(self.run.gate.audits, default=str))
        # Nothing but the MP4 and its result stays, and the job is a job.
        self.assertEqual(len(self.run.jobs.list_jobs()), 1)
        self.assertEqual(self.run.jobs.list_jobs()[0]["kind"], "export")
        self.assertFalse(list(self.directory.glob("*.part.mp4")))

    def test_the_same_call_again_returns_the_same_file_without_a_new_job(self) -> None:
        self.run(source="rec-1-0001", mode="export", start_ms=400, end_ms=2400, fps=10)
        first = list(self.directory.glob("export-*.mp4"))
        again = self.run(source="rec-1-0001", mode="export", start_ms=400, end_ms=2400, fps=10)
        self.assertEqual(list(self.directory.glob("export-*.mp4")), first)
        self.assertEqual(len(self.run.jobs.list_jobs()), 1)
        self.assertIn(str(first[0]), text(again))
        self.assertEqual(self.argv("helper-argv.json")[2:], ["10", "400.000", "2400.000"])

    def test_a_long_export_answers_with_its_job_and_a_later_call_gets_the_file(self) -> None:
        with mock.patch.object(exportlib, "WAIT_SECONDS", 0.3), \
                mock.patch.dict(os.environ, {"FAKE_FFMPEG_SLEEP": "1.5"}):
            first = self.run(source="rec-1-0001", mode="export")
            self.assertIn("still being encoded as job", text(first))
            self.assertIsNone(error_code(first))
            self.assertEqual(list(self.directory.glob("export-*.mp4")), [])
            # Asked again while it runs: the same job, not a second one.
            again = self.run(source="rec-1-0001", mode="export")
            self.assertIn("still being encoded", text(again))
            self.assertEqual(len(self.run.jobs.list_jobs()), 1)
        deadline = time.monotonic() + 20
        while not list(self.directory.glob("export-*.mp4")) and time.monotonic() < deadline:
            time.sleep(0.1)
        done = self.run(source="rec-1-0001", mode="export")
        self.assertIn("🎞 MP4", text(done))
        self.assertEqual(len(self.run.jobs.list_jobs()), 1)

    def test_a_region_crops_on_its_monitor_and_last_s_counts_back(self) -> None:
        self.run(source="rec-1-0001", mode="export", region=[2000, 100, 320, 240],
                 last_s=2.5)
        helper = self.argv("helper-argv.json")
        self.assertEqual(helper[1], "1")  # monitor 2 is track 1
        self.assertEqual(helper[3:], ["7500.000", "10000.000"])
        ffmpeg = self.argv("ffmpeg-argv.json")
        self.assertEqual(ffmpeg[ffmpeg.index("-vf") + 1], "crop=320:240:80:100,format=yuv420p")

    def test_the_size_limit_is_passed_to_ffmpeg(self) -> None:
        self.run.cfg.desktop.export_max_mb = 20
        self.run(source="rec-1-0001", mode="export")
        ffmpeg = self.argv("ffmpeg-argv.json")
        self.assertLessEqual(int(ffmpeg[ffmpeg.index("-fs") + 1]), 20 << 20)

    def test_embed_returns_a_video_resource_within_its_cap(self) -> None:
        result = self.run(source="rec-1-0001", mode="export", embed=True)
        resources = [b for b in blocks_of(result) if b.type == "resource"]
        self.assertEqual(len(resources), 1)
        resource = resources[0].resource
        self.assertEqual(resource.mimeType, "video/mp4")
        mp4 = next(self.directory.glob("export-*.mp4"))
        self.assertEqual(base64.b64decode(resource.blob), mp4.read_bytes())
        self.assertTrue(str(resource.uri).startswith("file://"))

    def test_embed_over_the_cap_is_left_out_and_says_so(self) -> None:
        self.run.cfg.desktop.export_embed_max_mb = 1
        with mock.patch.dict(os.environ, {"FAKE_FFMPEG_BYTES": str(2 << 20)}):
            result = self.run(source="rec-1-0001", mode="export", embed=True)
        self.assertEqual([b for b in blocks_of(result) if b.type == "resource"], [])
        self.assertIn("Not embedded", text(result))

    def test_a_failed_encode_is_an_error_and_the_next_call_tries_again(self) -> None:
        with mock.patch.dict(os.environ, {"FAKE_FFMPEG_FAIL": "1"}):
            result = self.run(source="rec-1-0001", mode="export")
        self.assertEqual(error_code(result), "RECORDING_FILES")
        self.assertIn("something broke", text(result))
        self.assertEqual(list(self.directory.glob("export-*")), [])
        ok = self.run(source="rec-1-0001", mode="export")
        self.assertIsNone(error_code(ok), text(ok))

    def test_a_recording_that_still_runs_is_not_exported(self) -> None:
        write_recording(self.root, "rec-2-0002", state="recording", end=None)
        self.run.share.current = {"id": "rec-2-0002", "state": "recording"}
        result = self.run(source="rec-2-0002", mode="export")
        self.assertIn("still recording", text(result))

    def test_the_history_is_clipped_first_and_takes_no_exact_times(self) -> None:
        refused = self.run(mode="export", start_ms=100)
        self.assertIn("give `last_s`", text(refused))
        result = self.run(mode="export", last_s=5)
        self.assertEqual(self.run.share.clips[0][0], 5)
        self.assertIn("kept as this clip", text(result))

    def test_fps_and_embed_belong_to_export(self) -> None:
        self.assertIn("belong to mode='export'", text(self.run(source="rec-1-0001", fps=10)))
        self.assertIn("belong to mode='export'",
                      text(self.run(source="rec-1-0001", mode="sheet", embed=True)))

    def test_a_full_disk_refuses_before_anything_runs(self) -> None:
        self.run.cfg.desktop.recording_total_max_mb = 256
        with mock.patch.object(toolslib.recordinglib, "total_bytes", return_value=256 << 20):
            result = self.run(source="rec-1-0001", mode="export")
        self.assertEqual(error_code(result), "RECORDING_LIMIT")
        self.assertEqual(self.run.jobs.list_jobs(), [])


class ExportJobTests(unittest.TestCase):
    """The job's own process: the MP4 appears only whole."""

    def test_a_crash_leaves_no_partial_file(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            helper = script(root / "helper", "import sys; sys.exit(3)\n")
            ffmpeg = script(root / "ffmpeg", FAKE_FFMPEG)
            plan = exportlib.Plan(
                recording="rec-1-0001", directory=raw, track=0, monitor=1, start_ms=0,
                end_ms=100, fps=10, source_size=(4, 1), crop=None, size=(4, 2),
                encoder="libx264", device="", max_bytes=1 << 20, helper=helper, ffmpeg=ffmpeg)
            began = time.monotonic()
            result = exportlib.run(plan)
            self.assertLess(time.monotonic() - began, 20)
            self.assertEqual(result["state"], "failed")
            self.assertFalse(plan.output.exists())
            self.assertFalse(plan.path(".part.mp4").exists())
            self.assertEqual(exportlib.read_result(plan)["state"], "failed")


if __name__ == "__main__":
    unittest.main()
