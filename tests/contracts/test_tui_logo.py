"""Home's live logo: bitmaps, colors and the click reactions,
drawn headless without a terminal."""

from __future__ import annotations

import asyncio
import sys
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
SCENERY_RS = ROOT / "rust/crates/pcbridge-ui/src/scenery.rs"
sys.path.insert(0, str(ROOT))

from pcbridge.tui import logo as L  # noqa: E402
from textual.app import App, ComposeResult  # noqa: E402


BASE = (41, 41, 41)


class LookTests(unittest.TestCase):
    def test_the_letters_keep_their_place_and_every_row_its_width(self) -> None:
        self.assertEqual({len(r) for r in L.WORD}, {63})
        self.assertEqual({len(r) for r in L.ARROW}, {13})
        self.assertEqual(len(L.WORD), len(L.ARROW))
        self.assertEqual(L.Logo().cells, (63, 9))
        for state in ("idle", "active", "error"):
            strips = L.Logo(state, base=BASE)._strips()
            self.assertEqual({s.cell_length for s in strips}, {63})

    @unittest.skipUnless(SCENERY_RS.exists(), "the Rust sources are not in this tree")
    def test_setup_draws_the_same_letters(self) -> None:
        source = SCENERY_RS.read_text(encoding="utf-8")
        self.assertIn("".join(f'    "{row}",\n' for row in L.WORD), source)

    def test_a_state_colors_the_letters_and_draws_nothing_around_them(self) -> None:
        letters = L.Logo("idle", base=BASE).pixels()
        self.assertEqual(len(letters), sum(row.count("#") for row in L.WORD))
        for state, channel in (("active", 2), ("error", 0)):
            for base in (BASE, None):       # with and without an OSC 11 answer
                pixels = L.Logo(state, base=base).pixels()
                self.assertEqual(set(pixels), set(letters))
                self.assertTrue(all(c[channel] == max(c) > min(c) for c in pixels.values()), state)

    def test_no_edge_is_half_lit(self) -> None:
        # Half-lit edges were gray squares: the logo looked broken (2.61.0).
        for state in ("idle", "active", "error"):
            pixels = L.Logo(state, base=BASE).pixels()
            for x in range(63):
                self.assertLessEqual(len({c for (at, _), c in pixels.items() if at == x}), 1)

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

    def test_the_arrow_is_green_in_every_state_even_at_the_bottom_of_a_breath(self) -> None:
        for state in ("idle", "active", "error"):
            logo = L.Logo(state, base=BASE)
            logo.upgrade = "arrow"
            with mock.patch.object(L.time, "monotonic", return_value=logo._t0):
                self.assertEqual(logo.breath(), L.BREATH_LOW)
                self.assertTrue(all(c[1] == max(c) > min(c) for c in logo.pixels().values()), state)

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
            with mock.patch.object(L.time, "monotonic", return_value=logo._t0):
                self.assertEqual(logo.breath(), 1.0)
            logo.launch()
            self.assertEqual((logo.upgrade, logo.pixels()), ("gone", {}))

        self.run_logo(body)
        self.run_logo(still, "none")


if __name__ == "__main__":
    unittest.main()
