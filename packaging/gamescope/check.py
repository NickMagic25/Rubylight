#!/usr/bin/env python3
"""Checks the pointer in the pictures Gamescope hands over, and what it tells a resized window.

Run it as the child of a headless Gamescope whose display is twice the window's size, in a session
with PipeWire. It prints one line a check and "PASSED" or "FAILED" last: Gamescope does not pass
its child's exit status on. Needs python-xlib, NumPy, PyGObject, GStreamer's pipewiresrc and libei.

    rubylight-gamescope --backend headless --adaptive-sync -W 1280 -H 800 -w 640 -h 400 -r 60 \\
        -- python3 packaging/gamescope/check.py
"""

import ctypes
import json
import os
import statistics
import subprocess
import threading
import time

import gi
import numpy
from Xlib import X, Xatom, display
from Xlib.protocol import event

gi.require_version("Gst", "1.0")
from gi.repository import Gst  # noqa: E402

RATE = 60
OUTPUT = (1280, 800)
GAME = (640, 400)
HOTSPOT = 4
failures = []


def check(what, good, detail=""):
    print(f"{'ok  ' if good else 'FAIL'} {what} {detail}", flush=True)
    if not good:
        failures.append(what)


class Mouse:
    """A sender on Gamescope's own libei socket."""

    SEAT_ADDED, DEVICE_RESUMED = 3, 8
    POINTER = 1

    def __init__(self):
        lib = self.lib = ctypes.CDLL("libei.so.1")
        pointer = ctypes.c_void_p
        for name in ("new_sender", "get_event", "event_get_seat", "event_get_device", "device_ref"):
            getattr(lib, f"ei_{name}").restype = pointer
        lib.ei_now.restype = ctypes.c_uint64
        self.ei = pointer(lib.ei_new_sender(None))
        assert lib.ei_setup_backend_socket(self.ei, os.environ["LIBEI_SOCKET"].encode()) == 0
        self.device = None
        end = time.monotonic() + 5
        while self.device is None:
            assert time.monotonic() < end, "no libei pointer"
            self.poll()
            time.sleep(0.01)
        lib.ei_device_start_emulating(self.device, 1)

    def poll(self):
        lib, pointer = self.lib, ctypes.c_void_p
        lib.ei_dispatch(self.ei)
        while found := lib.ei_get_event(self.ei):
            found = pointer(found)
            kind = lib.ei_event_get_type(found)
            if kind == self.SEAT_ADDED:
                seat = pointer(lib.ei_event_get_seat(found))
                lib.ei_seat_bind_capabilities(seat, self.POINTER, None)
            elif kind == self.DEVICE_RESUMED and self.device is None:
                self.device = pointer(lib.ei_device_ref(pointer(lib.ei_event_get_device(found))))
            lib.ei_event_unref(found)

    def move(self, x, y):
        self.poll()
        self.lib.ei_device_pointer_motion(self.device, ctypes.c_double(x), ctypes.c_double(y))
        self.lib.ei_device_frame(self.device, ctypes.c_uint64(self.lib.ei_now(self.ei)))
        self.poll()

    def to(self, x, y):
        self.move(-5000, -5000)
        self.move(x, y)


class Capture:
    """The pictures: when each came, the red pointer's box in it and the window's blue."""

    def __init__(self):
        self.pictures = []
        self.lock = threading.Lock()
        Gst.init(None)
        self.pipe = Gst.parse_launch(
            f"pipewiresrc path={self.node()} ! video/x-raw,format=BGRx "
            "! appsink name=out emit-signals=true sync=false max-buffers=8"
        )
        self.pipe.get_by_name("out").connect("new-sample", self.arrived)
        self.pipe.set_state(Gst.State.PLAYING)

    @staticmethod
    def node():
        ours, pid = set(), os.getpid()
        while pid > 1:
            ours.add(pid)
            with open(f"/proc/{pid}/stat") as stat:
                pid = int(stat.read().rsplit(")", 1)[1].split()[1])
        dump = json.loads(subprocess.check_output(["pw-dump"]))
        props = {o["id"]: (o.get("info") or {}).get("props") or {} for o in dump}
        for number, p in props.items():
            client = props.get(p.get("client.id"), {})
            if p.get("media.class") == "Video/Source" and client.get("application.process.id") in ours:
                return number
        raise SystemExit("FAILED: Gamescope has no PipeWire stream")

    def arrived(self, sink):
        now = time.monotonic()
        buffer = sink.emit("pull-sample").get_buffer()
        ok, data = buffer.map(Gst.MapFlags.READ)
        if ok:
            pixels = numpy.frombuffer(data.data, numpy.uint8)
            pixels = pixels.reshape(OUTPUT[1], -1, 4)
            red = (pixels[:, :, 2] > 200) & (pixels[:, :, 1] < 60)
            rows, columns = red.any(axis=1).nonzero()[0], red.any(axis=0).nonzero()[0]
            box = None
            if len(rows):
                box = (columns[0], rows[0], columns[-1] - columns[0] + 1, rows[-1] - rows[0] + 1)
                box = tuple(int(v) for v in box)
            blue = int(pixels[OUTPUT[1] - 20, OUTPUT[0] - 20, 0])
            buffer.unmap(data)
            with self.lock:
                self.pictures.append((now, box, blue))
        return Gst.FlowReturn.OK

    def since(self, start):
        with self.lock:
            return [p for p in self.pictures if p[0] >= start]

    def last(self):
        with self.lock:
            return self.pictures[-1]


class Game:
    def __init__(self):
        self.d = display.Display()
        self.screen = self.d.screen()
        self.window = self.screen.root.create_window(
            0, 0, *GAME, 0, self.screen.root_depth, background_pixel=0x40, event_mask=X.StructureNotifyMask
        )
        self.gc = self.window.create_gc()
        self.window.map()
        self.d.sync()

    def cursor(self, size):
        """A red square, or nothing at all for size 0."""
        def bitmap(side):
            made = self.window.create_pixmap(32, 32, 1)
            gc = made.create_gc(foreground=0)
            made.fill_rectangle(gc, 0, 0, 32, 32)
            gc.change(foreground=1)
            if side:
                made.fill_rectangle(gc, 0, 0, side, side)
            return made
        shape = bitmap(size)
        red = (0xFFFF, 0, 0)
        self.window.change_attributes(cursor=shape.create_cursor(shape, red, red, HOTSPOT, HOTSPOT))
        self.d.sync()

    def draw(self, blue):
        self.gc.change(foreground=blue)
        self.window.fill_rectangle(self.gc, 0, 0, *GAME)
        self.d.flush()


def pointer_checks():
    game = Game()
    capture = Capture()
    mouse = Mouse()
    game.cursor(16)
    time.sleep(1)
    check("a still window gives a picture", bool(capture.since(0)))

    for place in [(100, 100), (500, 300)]:
        mouse.to(*place)
        time.sleep(0.5)
        want = tuple(v * OUTPUT[0] // GAME[0] - HOTSPOT for v in place) + (16, 16)
        got = capture.last()[1]
        near = got and all(abs(a - b) <= 2 for a, b in zip(got, want))
        check("the pointer is where it clicks", bool(near), f"{got}, wanted {want}")

    start = time.monotonic()
    time.sleep(2)
    check("a resting pointer makes no pictures", not capture.since(start), len(capture.since(start)))

    game.cursor(28)
    time.sleep(0.5)
    got = capture.last()[1]
    check("a new shape shows without a move", bool(got) and got[2:] == (28, 28), got)

    game.cursor(0)
    time.sleep(0.5)
    check("a hidden pointer is gone", capture.last()[1] is None, capture.last()[1])
    start = time.monotonic()
    for step in range(200):
        mouse.move(1 if step % 100 < 50 else -1, 0)
        time.sleep(0.004)
    check("a hidden pointer makes no pictures", not capture.since(start), len(capture.since(start)))

    game.cursor(16)
    mouse.to(300, 200)
    time.sleep(0.5)
    start = time.monotonic()
    while time.monotonic() < start + 3:
        mouse.move(1 if int(time.monotonic() * 4) % 2 else -1, 0)
        time.sleep(0.002)
    rate = len(capture.since(start)) / 3
    check("a moving pointer keeps to the stream's rate", RATE * 0.5 < rate < RATE * 1.05, f"{rate:.1f}/s")

    results = {}
    for moving in (False, True, False, True):
        results.setdefault(moving, []).extend(play(game, capture, mouse, moving))
    still, moved = results[False], results[True]
    # A picture for the pointer alone could take the turn of the game's next one.
    late = statistics.median(moved) - statistics.median(still)
    detail = f"{len(still)} and {len(moved)} pictures, {late * 1000:+.1f} ms"
    check("a moving pointer holds no game back", late < 0.004 and len(moved) > len(still) * 0.95, detail)
    game.window.destroy()
    game.d.sync()


def play(game, capture, mouse, moving, seconds=5):
    """A game at the stream's rate. How long each of its pictures took."""
    drawn = {}
    start = time.monotonic()
    stop = threading.Event()

    def shake():
        while not stop.is_set():
            mouse.move(1 if int(time.monotonic() * 4) % 2 else -1, 0)
            time.sleep(0.002)

    hand = threading.Thread(target=shake)
    if moving:
        hand.start()
    for number in range(seconds * RATE):
        blue = 20 + number % 200
        drawn.setdefault(blue, []).append(time.monotonic())
        game.draw(blue)
        time.sleep(max(0, start + (number + 1) / RATE - time.monotonic()))
    time.sleep(0.2)
    stop.set()
    if moving:
        hand.join()
    took, before = [], None
    for at, _, blue in capture.since(start):
        if blue != before and blue in drawn:
            took.append(at - max((t for t in drawn[blue] if t <= at), default=at))
        before = blue
    return took


def configure_check():
    """Steam's Big Picture window: made at 1280x800, then full screen and a request at once."""
    d = display.Display()
    root = d.screen().root
    window = root.create_window(0, 0, 320, 200, 0, d.screen().root_depth, event_mask=X.StructureNotifyMask)
    # With a Steam id, Gamescope resizes the window for full screen and not as it opens.
    window.change_property(d.intern_atom("STEAM_GAME"), Xatom.CARDINAL, 32, [769])
    window.map()
    d.flush()
    told, asked, end = None, False, time.monotonic() + 3
    while time.monotonic() < end:
        if not d.pending_events():
            time.sleep(0.005)
            continue
        news = d.next_event()
        if news.type == X.MapNotify and not asked:
            asked = True
            state, full = d.intern_atom("_NET_WM_STATE"), d.intern_atom("_NET_WM_STATE_FULLSCREEN")
            wish = event.ClientMessage(window=window, client_type=state, data=(32, [1, full, 0, 1, 0]))
            root.send_event(wish, event_mask=X.SubstructureRedirectMask | X.SubstructureNotifyMask)
            window.configure(x=0, y=0)
            d.flush()
        elif news.type == X.ConfigureNotify:
            told = (news.width, news.height)
    now = window.get_geometry()
    size = (now.width, now.height)
    check("a window is told its real size", size == GAME == told, f"is {size}, told {told}")
    window.destroy()
    d.sync()


configure_check()
pointer_checks()
print("FAILED" if failures else "PASSED", flush=True)
