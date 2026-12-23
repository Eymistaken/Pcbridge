"""Home's live logo: bitmaps, colors, glow and the click reactions,
drawn headless without a terminal."""

from __future__ import annotations

import asyncio
import sys
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from pcbridge.tui import logo as L  # noqa: E402
from textual.app import App, ComposeResult  # noqa: E402


BASE = (41, 41, 41)


class LookTests(unittest.TestCase):
    def test_the_letters_keep_their_place_and_every_row_its_width(self) -> None:
        self.assertEqual({len(r) for r in L.WORD}, {56})
        self.assertEqual({len(r) for r in L.ARROW}, {13})
        self.assertEqual(L.Logo().cells, (66, 9))
        for state in ("idle", "active", "error"):
            strips = L.Logo(state, base=BASE)._strips()
            self.assertEqual({s.cell_length for s in strips}, {66})

    def test_only_a_state_glows_and_only_over_a_known_background(self) -> None:
        letters = set(L.Logo("idle", base=BASE).pixels())
        self.assertEqual(set(L.Logo("active").pixels()), letters)        # no OSC 11 answer
        for state, channel in (("active", 2), ("error", 0)):
            pixels = L.Logo(state, base=BASE).pixels()
            halo = {p: c for p, c in pixels.items() if p not in letters}
            self.assertGreater(len(halo), len(letters) / 2)
            self.assertTrue(all(c[channel] == max(c) for c in halo.values()), state)

    def test_the_glow_fades_out_without_an_edge(self) -> None:
        pixels = L.Logo("active", base=BASE).pixels()
        steps = [abs(pixels.get((x, y), BASE)[2] - BASE[2])
                 for y in (0, 17) for x in range(66)]
        self.assertLess(max(steps), 24)      # the canvas cuts nothing bright

    def test_osc11_replies_are_parsed(self) -> None:
        self.assertEqual(L.parse_osc11("\x1b]11;rgb:1e1e/2b2b/2222\x07"), (30, 43, 34))
        self.assertEqual(L.parse_osc11("\x1b]11;rgb:ff/80/00\x1b\\"), (255, 128, 0))
        self.assertIsNone(L.parse_osc11(""))
        self.assertIsNone(L.parse_osc11("garbage"))


class LogoApp(App):
    def compose(self) -> ComposeResult:
        yield L.Logo(id="logo", base=BASE)


class MotionTests(unittest.TestCase):
    def run_logo(self, body, level: str = "full") -> None:
        async def go() -> None:
            app = LogoApp()
            app.animation_level = level
            async with app.run_test() as pilot:
                await body(app.query_one("#logo", L.Logo), pilot)

        asyncio.run(go())

    def test_a_state_eases_in_a_job_breathes_and_an_idle_logo_rests(self) -> None:
        async def body(logo, pilot):
            logo.set_state("active")
            await pilot.pause(0.15)
            self.assertTrue(0 < logo.levels["blue"] < 1, logo.levels)
            await pilot.pause(2)
            self.assertEqual(logo.levels["breathe"], 1.0)
            self.assertIsNotNone(logo._timer)
            logo.set_state("idle")
            for _ in range(60):
                await pilot.pause(0.1)
                if logo._timer is None:
                    break
            self.assertIsNone(logo._timer)
            self.assertEqual(set(logo.levels.values()), {0.0})

        self.run_logo(body)

    def test_a_breath_is_drawn_once_and_then_repeated(self) -> None:
        logo = L.Logo("active", base=BASE)
        logo.levels["breathe"] = 1.0
        with mock.patch.object(L.time, "monotonic") as clock:
            for turn in range(3):
                for step in range(108):
                    clock.return_value = logo._t0 + L.BREATH_S * (turn + step / 108)
                    logo.render_line(0)
                if not turn:
                    drawn = len(logo._frames)
        self.assertEqual(len(logo._frames), drawn)
        self.assertLess(drawn, 50)

    def test_a_click_sweeps_once_and_without_motion_nothing_moves(self) -> None:
        async def body(logo, pilot):
            await pilot.click("#logo")
            await pilot.pause(0.1)
            self.assertIsNotNone(logo.progress)
            await pilot.pause(L.SWEEP_S + 0.3)
            self.assertIsNone(logo.progress)

        async def still(logo, pilot):
            await pilot.click("#logo")
            logo.set_state("error")
            self.assertEqual((logo.progress, logo.levels["red"], logo._timer), (None, 1.0, None))
            logo.show_arrow()
            self.assertEqual(logo.upgrade, "arrow")
            logo.launch()
            self.assertEqual((logo.upgrade, logo.pixels()), ("gone", {}))

        self.run_logo(body)
        self.run_logo(still, "none")


if __name__ == "__main__":
    unittest.main()
