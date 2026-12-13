#!/usr/bin/env python3
"""A small window whose box changes color at a fixed rate, for the live
recording test (`capture_record_live.rs`).

Run with the SYSTEM python3: GTK lives there, not in the venv. It only
draws and sends no input (like any new window it may get the focus when it
opens). It exits on stdin EOF, on `quit` and on its own after `--timeout`
seconds, so a test that dies can never leave it behind.

The box changes color `--rate` times a second, by the frame clock, so a
recording that keeps every frame the compositor paints should see about
that many changes a second in the box (V0: 589 of 599 at 60 a second).

Protocol, one line each way:

    -> ready <changes>       the window has painted; <changes> so far
    <- count
    -> count <changes>       how many colors it has shown
    <- quit
"""

from __future__ import annotations

import argparse
import sys
import threading

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import GLib, Gtk  # noqa: E402


class Motion:
    def __init__(self, app: Gtk.Application, rate: float) -> None:
        self.app = app
        self.rate = rate
        self.changes = 0
        self.started_us: int | None = None
        self.announced = False

    def draw(self, _area, cr, width, height) -> None:
        value = (self.changes * 37) % 256
        cr.set_source_rgb(value / 255.0, (255 - value) / 255.0, 0.5)
        cr.rectangle(0, 0, width, height)
        cr.fill()

    def tick(self, area: Gtk.DrawingArea, clock) -> bool:
        now = clock.get_frame_time()
        if self.started_us is None:
            self.started_us = now
        due = int((now - self.started_us) / 1_000_000 * self.rate)
        if due != self.changes:
            self.changes = due
            area.queue_draw()
        if not self.announced:
            self.announced = True
            print(f"ready {self.changes}", flush=True)
        return GLib.SOURCE_CONTINUE

    def activate(self, app: Gtk.Application) -> None:
        window = Gtk.ApplicationWindow(application=app, title="pcbridge motion test")
        window.set_default_size(320, 240)
        area = Gtk.DrawingArea()
        area.set_draw_func(self.draw)
        area.add_tick_callback(self.tick)
        window.set_child(area)
        window.present()


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--rate", type=float, default=60.0)
    parser.add_argument("--timeout", type=float, default=30.0)
    args = parser.parse_args()
    app = Gtk.Application(application_id="dev.pcbridge.MotionTest")
    motion = Motion(app, args.rate)
    app.connect("activate", motion.activate)

    def commands() -> None:
        for line in sys.stdin:
            word = line.strip()
            if word == "count":
                GLib.idle_add(lambda: print(f"count {motion.changes}", flush=True) and False)
            elif word == "quit":
                break
        GLib.idle_add(app.quit)

    threading.Thread(target=commands, daemon=True).start()
    GLib.timeout_add(int(args.timeout * 1000), app.quit)
    app.hold()
    return app.run([])


if __name__ == "__main__":
    sys.exit(main())
