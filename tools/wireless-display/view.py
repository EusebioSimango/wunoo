#!/usr/bin/env python3
"""Shows the screen of a phone that is linked directly to this computer, with sound, mouse and keyboard.

    view.py ADDRESS [PORT] [RTP PORT] [SECONDS] [--catch]

display.py makes the link and starts this. It prints what is agreed with the phone and how quick it is,
never what is seen or typed. SECONDS is 0 for as long as you like. With --catch it begins with the mouse of the phone.
"""

import ctypes as C, os, queue, select, socket, struct, sys, threading, time

A = [a for a in sys.argv[1:] if not a.startswith("--")]
HOST, PORT, RTP, SECS = (
    A[0],
    int(A[1]) if len(A) > 1 else 7236,
    int(A[2]) if len(A) > 2 else 41028,
    int(A[3]) if len(A) > 3 else 0,
)
ONLY, CATCH = "--only-picture" in sys.argv, "--catch" in sys.argv


def say(*a):
    print(time.strftime("%T"), *a, flush=True)


P, I, B = C.c_void_p, C.c_int, C.c_char_p


def fn(lib, name, res, *args):
    f = getattr(lib, name)
    f.restype, f.argtypes = res, args
    return f


# ---- decoding
def libraries():
    # Those of FFmpeg that belong together, the newest first.
    for codec, util, resample in ((62, 60, 6), (61, 59, 5), (60, 58, 4), (59, 57, 4), (58, 56, 3)):
        try:
            return (
                C.CDLL(f"libavcodec.so.{codec}"),
                C.CDLL(f"libavutil.so.{util}"),
                C.CDLL(f"libswresample.so.{resample}"),
            )
        except OSError:
            pass
    sys.exit("FFmpeg is missing. Install the package ffmpeg.")


av, ut, sw = libraries()
find, new_ctx, open_, send_, recv_ = (
    fn(av, "avcodec_find_decoder_by_name", P, B),
    fn(av, "avcodec_alloc_context3", P, P),
    fn(av, "avcodec_open2", I, P, P, P),
    fn(av, "avcodec_send_packet", I, P, P),
    fn(av, "avcodec_receive_frame", I, P, P),
)
new_pkt, flush_ = fn(av, "av_packet_alloc", P), fn(av, "avcodec_flush_buffers", None, P)
new_frame, opt = fn(ut, "av_frame_alloc", P), fn(ut, "av_opt_set", I, P, B, B, I)
fn(ut, "av_log_set_level", None, I)(-8)


class Decoder:
    def __init__(self, name, **opts):
        c = find(name)
        self.ctx = new_ctx(c)
        for k, v in opts.items():
            opt(self.ctx, k.encode(), v, 0)
        if open_(self.ctx, c, None) < 0:
            raise RuntimeError("no decoder")
        self.pkt, self.frame = new_pkt(), new_frame()

    def go(self, data):
        buf = C.create_string_buffer(data, len(data) + 64)
        C.cast(self.pkt + 24, C.POINTER(P))[0] = C.addressof(buf)
        C.cast(self.pkt + 32, C.POINTER(I))[0] = len(data)
        ok = send_(self.ctx, self.pkt) >= 0
        while recv_(self.ctx, self.frame) >= 0:
            yield self.frame
        self.ok = ok


def field(p, at, kind=I):
    return C.cast(p + at, C.POINTER(kind))[0]


class Spec(C.Structure):
    _fields_ = [
        ("freq", I),
        ("format", C.c_uint16),
        ("channels", C.c_uint8),
        ("silence", C.c_uint8),
        ("samples", C.c_uint16),
        ("pad", C.c_uint16),
        ("size", C.c_uint32),
        ("cb", P),
        ("user", P),
    ]


# ---- sound: evenly, however unevenly it gets here
class Layout(C.Structure):
    _fields_ = [("order", I), ("channels", I), ("mask", C.c_uint64), ("more", P)]


def swr_new(kind, rate):
    """From what the phone sends to 48000 a second, left and right, 16 bits."""
    if not hasattr(sw, "swr_alloc_set_opts2"):
        return fn(sw, "swr_alloc_set_opts", P, P, C.c_int64, I, I, C.c_int64, I, I, I, P)(
            None, 3, 1, 48000, 3, kind, rate, 0, None
        )
    s, two = P(), C.byref(Layout(1, 2, 3, None))
    fn(sw, "swr_alloc_set_opts2", I, P, P, I, I, P, I, I, I, P)(C.byref(s), two, 1, 48000, two, kind, rate, 0, None)
    return s.value


swr_init, swr_go, swr_bend = (
    fn(sw, "swr_init", I, P),
    fn(sw, "swr_convert", I, P, P, I, P, I),
    fn(sw, "swr_set_compensation", I, P, I, I),
)


class Sound:
    """A little always waits. How much: more after a gap, less again if all goes well. It gets there by playing a very little faster or slower: 0.3 %, which nobody hears, and more only if it is about to run dry or far too much waits, not by cutting."""

    def __init__(self, S):
        self.S, self.size, self.add, self.dev, self.kind, self.aim, self.low, self.turn, self.good = (
            S,
            fn(S, "SDL_GetQueuedAudioSize", C.c_uint32, C.c_uint32),
            fn(S, "SDL_QueueAudio", I, C.c_uint32, B, C.c_uint32),
            0,
            None,
            130.0,
            1e9,
            time.time(),
            time.time(),
        )
        self.swr, self.out, self.began, self.skip = None, C.create_string_buffer(65536), False, False
        self.zero()

    def zero(self):
        self.gaps, self.cut, self.cuts, self.waits = 0, 0, 0, []

    def play(self, kind, rate, planes, n):
        if not self.dev:
            want = Spec(48000, 0x8010, 2, 0, 1024, 0, 0, None, None)
            self.dev = fn(self.S, "SDL_OpenAudioDevice", C.c_uint32, B, I, P, P, I)(None, 0, C.byref(want), None, 0)
            if not self.dev:
                return
            fn(self.S, "SDL_PauseAudioDevice", None, C.c_uint32, I)(self.dev, 0)
        if (kind, rate) != self.kind:
            self.kind = (kind, rate)
            self.swr = swr_new(kind, rate)
            swr_init(self.swr)
            swr_bend(self.swr, 0, 48000)
        q, now = self.size(self.dev) / 192, time.time()
        self.waits.append(q)
        fresh = q == 0
        if fresh:
            # After a pause, what was held back comes all at once and is enough again. Only at the very start is there nothing yet.
            first = int(self.aim) if not self.began else 10
            if self.began:
                self.gaps += 1
                self.aim = min(self.aim + 20, 200)
                self.good = now
            self.add(self.dev, bytes(first * 192), first * 192)
            self.low, self.turn, self.began = 1e9, now, True
        else:
            self.low = min(self.low, q)
        if now - self.turn > 3:
            off = self.low - self.aim * 0.7
            most = 480 if self.low < 25 or off > 90 else 144
            swr_bend(self.swr, 0 if abs(off) < 20 else int(max(-most, min(most, -off * 4))) * 3, 144000)
            self.low, self.turn = 1e9, now
            if now - self.good > 15:
                self.good, self.aim = now, max(110, self.aim - 5)
        o = (P * 1)(C.addressof(self.out))
        m = swr_go(self.swr, o, 16384, (P * 2)(*planes), n)
        # Far too much waits: once left out until it is right again, not many times a bit.
        if q > self.aim + 150 and not self.skip:
            self.skip = True
            self.cuts += 1
        if self.skip and q > self.aim:
            self.cut += 1
            return
        if self.skip:
            self.skip, fresh = False, True
            self.low, self.turn = 1e9, now
        if m > 0:
            d = self.out.raw[: m * 4]
            if fresh:
                x = memoryview(bytearray(d)).cast("h")
                k = min(240, m)
                x[: 2 * k] = memoryview(
                    struct.pack(f"{2 * k}h", *(int(v * (i // 2) / k) for i, v in enumerate(x[: 2 * k])))
                ).cast("h")
                d = bytes(x)
            self.add(self.dev, d, len(d))


# ---- what the phone sends: RTP with a transport stream in it
class Stream:
    def __init__(self, sound, hands):
        self.sound_out, self.hands = sound, hands
        self.lock, self.latest = threading.Lock(), None
        self.pmt = self.vid = self.aud = None
        self.vbuf, self.need, self.abuf = bytearray(), 0, bytearray()
        self.pts = None
        self.work, self.gap, self.apts, self.ahz = queue.Queue(), False, None, 48000
        self.rest = []
        self.v = Decoder(b"h264", flags=b"low_delay", threads=b"4", thread_type=b"slice")
        self.a = None
        self.kind = None
        self.zero()
        self.behind, self.jumped = False, 0
        self.broken, self.wake, self.want_key, self.asked, self.seq, self.fast = (
            True,
            lambda: None,
            lambda: None,
            0,
            None,
            None,
        )
        self.s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20)
        self.s.bind(("0.0.0.0", RTP))

    def zero(self):
        self.n = dict(
            left=0.0,
            jumps=0,
            pictures=0,
            shown=0,
            bytes=0,
            lost=0,
            dec=0.0,
            late=[],
            ends={"length": 0, "filling": 0, "next": 0, "quiet": 0},
            since=time.time(),
        )

    def run(self):
        while True:
            r, _, _ = select.select([self.s], [], [], 0.008 if self.vbuf else 1)
            if not r:
                if self.vbuf and not self.need:
                    self.done("quiet")
                continue
            d, who = self.s.recvfrom(65536)
            if who[0] != HOST or len(d) < 12:
                continue
            seq = struct.unpack_from(">H", d, 2)[0]
            if self.seq is not None and (gap := (seq - self.seq - 1) & 0xFFFF):
                if gap > 0x8000:
                    continue
                self.n["lost"] += gap
                self.gap = True
                self.work.put(None)
                self.vbuf.clear()
                self.need = 0
            self.seq = seq
            self.n["bytes"] += len(d)
            if self.behind:
                # Too late to be of use. What waits is thrown away, and it goes on with a new whole picture.
                self.behind = False
                self.n["jumps"] += 1
                self.s.setblocking(False)
                try:
                    while True:
                        self.s.recvfrom(65536)
                except BlockingIOError:
                    pass
                self.s.setblocking(True)
                self.vbuf.clear()
                self.need = 0
                self.work.put(None)
                self.gap = True
                self.seq, self.fast = None, None
                continue
            for i in range(12 + 4 * (d[0] & 15), len(d) - 187, 188):
                self.ts(d[i : i + 188])

    def ts(self, t):
        if t[0] != 0x47:
            return
        pid, start, at = (t[1] & 31) << 8 | t[2], t[1] & 0x40, 4
        if t[3] & 0x20:
            at += 1 + t[4]
        if not t[3] & 0x10 or at >= 188:
            return
        if pid == self.vid:
            self.video(t, at, start)
        elif pid == self.aud:
            self.sound(t, at, start)
        elif pid == 0 and start:
            s = at + 1 + t[at]
            self.pmt = (t[s + 10] & 31) << 8 | t[s + 11]
        elif pid == self.pmt and start:
            s = at + 1 + t[at]
            end = s + 3 + ((t[s + 1] & 15) << 8 | t[s + 2]) - 4
            p = s + 12 + ((t[s + 10] & 15) << 8 | t[s + 11])
            while p + 5 <= min(end, 188):
                k, e = t[p], (t[p + 1] & 31) << 8 | t[p + 2]
                if k == 0x1B:
                    self.vid = e
                if k in (0x0F, 0x83):
                    self.aud, self.kind = e, k
                p += 5 + ((t[p + 3] & 15) << 8 | t[p + 4])

    def video(self, t, at, start):
        if start:
            if self.vbuf:
                self.done("next")
            size, head = t[at + 4] << 8 | t[at + 5], t[at + 8]
            if t[at + 7] & 0x80:
                q = t[at + 9 : at + 14]
                self.pts = ((q[0] >> 1 & 7) << 30 | q[1] << 22 | (q[2] >> 1) << 15 | q[3] << 7 | q[4] >> 1) / 90000
            self.need = size - 3 - head if size else 0
            at += 9 + head
        elif not self.vbuf:
            return
        self.vbuf += t[at:]
        if self.need and len(self.vbuf) >= self.need:
            self.done("length")
        # The last part of a picture is filled up to the size of a packet. So there is no need to wait for the next one.
        elif not self.need and not start and t[3] & 0x20 and (t[4] == 0 or t[5] == 0):
            self.done("filling")

    def done(self, how):
        data = bytes(self.vbuf[: self.need] if self.need else self.vbuf)
        self.vbuf.clear()
        self.need = 0
        self.n["ends"][how] += 1
        self.n["pictures"] += 1
        now = time.time()
        if self.pts is not None:
            off = now - self.pts
            self.fast = off if self.fast is None else min(self.fast + 0.00002, off)
            self.n["late"].append(off - self.fast)
            self.behind = not self.broken and off - self.fast > 0.35 and now - self.jumped > 2
        self.work.put((data, now))

    def pictures(self):
        while True:
            x = self.work.get()
            if self.work.qsize() > 8:
                # It cannot keep up. What waits is left out, and it goes on with a new whole picture.
                while not self.work.empty():
                    self.work.get()
                x = None
                self.n["jumps"] += 1
            if x is None:
                self.broken, self.asked = True, 0
            else:
                self.picture(*x)

    def picture(self, data, came):
        now = time.time()
        if self.broken:
            if not any(data[i + 3] & 31 == 5 for i in find_all(data)):
                if now - self.asked > 0.5:
                    self.asked = now
                    self.want_key()
                return
            self.broken = False
            self.jumped = now
            flush_(self.v.ctx)
        for f in self.v.go(data):
            w, h = field(f, 104), field(f, 108)
            pic = (
                w,
                h,
                [
                    (
                        C.string_at(field(f, 8 * i, P), field(f, 64 + 4 * i) * (h if i == 0 else h // 2)),
                        field(f, 64 + 4 * i),
                    )
                    for i in range(3)
                ],
            )
            h, big = self.hands, len(data)
            if h.began and now >= h.began:
                # The first picture after a rest that is clearly bigger than the ones in the rest.
                if big > 2 * max(self.rest, default=0) + 150 and self.rest:
                    h.took.append(now - h.began)
                    h.began = 0
                elif now - h.began > 1:
                    h.began = 0
            elif now - h.moved > 0.3:
                self.rest = (self.rest + [big])[-12:]
            with self.lock:
                self.latest = pic
            self.wake()
        self.n["dec"] += time.time() - now
        if not self.v.ok:
            self.broken = True

    def sound(self, t, at, start):
        if start:
            self.flush_sound()
            if t[at + 7] & 0x80:
                q = t[at + 9 : at + 14]
                p = ((q[0] >> 1 & 7) << 30 | q[1] << 22 | (q[2] >> 1) << 15 | q[3] << 7 | q[4] >> 1) / 90000
                if self.apts is not None and not self.gap and 0.01 < p - self.apts < 5:
                    self.n["left"] += p - self.apts
                self.apts, self.gap = p, False
            at += 9 + t[at + 8]
        self.abuf += t[at:]
        if len(self.abuf) > 65536:
            self.abuf.clear()

    def flush_sound(self):
        d = bytes(self.abuf)
        self.abuf.clear()
        if self.kind == 0x83 and len(d) > 4:
            n = (len(d) - 4) // 4 * 4
            x = bytearray(n)
            x[0::2], x[1::2] = d[5 : 4 + n : 2], d[4 : 4 + n : 2]
            b = C.create_string_buffer(bytes(x))
            self.sound_out.play(1, 48000, [C.addressof(b), None], n // 4)
        while self.kind == 0x0F and len(d) > 7 and d[0] == 0xFF and d[1] & 0xF0 == 0xF0:
            n = (d[3] & 3) << 11 | d[4] << 3 | d[5] >> 5
            if n < 8 or n > len(d):
                break
            self.a = self.a or Decoder(b"aac")
            rate = d[2] >> 2 & 15
            for f in self.a.go(d[:n]):
                self.sound_out.play(
                    8,
                    (96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000)[min(8, rate)],
                    [field(f, 0, P), field(f, 8, P) or field(f, 0, P)],
                    field(f, 112),
                )
                if self.apts is not None:
                    self.apts += field(f, 112) / (48000 if rate == 3 else 44100 if rate == 4 else 48000)
            d = d[n:]


def find_all(d):
    i = d.find(b"\0\0\1")
    while 0 <= i < len(d) - 3:
        yield i
        i = d.find(b"\0\0\1", i + 3)


# ---- mouse and keyboard, as devices of their own there
KEYS = bytes.fromhex("05010906a101050719e029e71500250175019508810295017508810395067508150026ff000507190029ff8100c0")
MOUSE = bytes.fromhex(
    "05010902a1010901a1000509190129051500250195057501810295017503810105010930093116018026ff7f751095028106093815812"
    "57f750895018106050c0a38029501"
    "8106c0c0"
)


class Hands:
    catch, there = CATCH, False

    def real(self):
        if not self.there:
            self.there = True
            self.put(1, 1, MOUSE)

    def __init__(self):
        self.s = None
        self.down, self.mods, self.buttons = [], 0, 0
        self.dx = self.dy = 0
        self.last = 0
        self.moved = self.began = 0
        self.took = []
        self.at, self.new, self.held = (0, 0), False, 0

    def open(self, port):
        try:
            s = socket.create_connection((HOST, port), 4)
            s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            s.setsockopt(socket.IPPROTO_IP, socket.IP_TOS, 0xB8)
            s.settimeout(2)
        except OSError as e:
            return say("mouse and keyboard: cannot reach the phone for them:", e)
        self.s = s
        self.put(0, 1, KEYS)
        self.catch and self.real()
        say("mouse and keyboard: told the phone about them")

    def put(self, kind, usage, data):
        if not self.s:
            return
        self.out(1, struct.pack(">BBBH", 1, kind, usage, len(data)) + data)

    def out(self, category, body):
        body += b"\0" * (len(body) % 2)
        try:
            self.s.sendall(struct.pack(">BBH", 0, category, 4 + len(body)) + body)
        except OSError as e:
            say("mouse and keyboard: the phone does not take them any more:", e)
            self.s = None

    def key(self, code, on):
        if 0xE0 <= code <= 0xE7:
            self.mods = self.mods | 1 << code - 0xE0 if on else self.mods & ~(1 << code - 0xE0)
        elif 4 <= code < 0xE0:
            if on and code not in self.down:
                self.down = (self.down + [code])[-6:]
            if not on and code in self.down:
                self.down.remove(code)
        self.put(0, 0, bytes([self.mods, 0, *self.down, *[0] * (6 - len(self.down))]))

    def mouse(self, wheel=0, side=0):
        c = lambda v, m: max(-m, min(m, v))
        self.put(
            1, 0, struct.pack("<Bhhbb", self.buttons, c(self.dx, 32767), c(self.dy, 32767), c(wheel, 127), c(side, 127))
        )
        self.dx = self.dy = 0
        self.last = time.time()

    def button(self, b, on):
        self.buttons = self.buttons | b if on else self.buttons & ~b
        self.mouse()

    # Exact places: this computer shows its own pointer at once, and the phone only gets told where it is.
    # 0 is down, 1 up, 2 moved (also without a button). Two places at once are the right button there.
    def point(self, what, right=False):
        if not self.s:
            return
        x, y = self.at
        self.new = False
        self.last = self.moved = time.time()
        if what == 0:
            self.began = self.last
        d = bytes([1 + right]) + b"".join(struct.pack(">BHH", i, x, y) for i in range(1 + right))
        self.out(0, struct.pack(">BH", what, len(d)) + d)

    def click(self, b, on):
        if on and self.held or not on and self.held != b or b not in (1, 3):
            return
        self.held = b if on else 0
        self.point(0 if on else 1, b == 3)

    def turn(self, up, right):
        for kind, v in ((6, up), (7, right)):
            if v and self.s:
                self.out(0, struct.pack(">BHH", kind, 2, 1 << 14 | (v > 0) << 13 | min(abs(v), 100)))

    def let_go(self):
        if self.held:
            self.click(self.held, False)
        if self.down or self.mods:
            self.down, self.mods = [], 0
            self.put(0, 0, bytes(8))
        if self.buttons:
            self.buttons = 0
            self.mouse()


# ---- what is agreed with the phone
class Talk(threading.Thread):
    def __init__(self, hands):
        super().__init__(daemon=True)
        self.hands, self.over, self.s, self.n, self.asked, self.url, self.session, self.out = (
            hands,
            False,
            None,
            0,
            {},
            None,
            None,
            threading.Lock(),
        )

    HAS = {
        "wfd_video_formats": "40 00 02 10 000001E1 00000000 00000000 00 0000 0000 00 none none",
        "wfd_audio_codecs": "LPCM 00000002 00, AAC 00000001 00",
        "wfd_client_rtp_ports": f"RTP/AVP/UDP;unicast {RTP} 0 mode=play",
        "wfd_uibc_capability": "input_category_list=GENERIC, HIDC;generic_cap_list=Keyboard, Mouse, SingleTouch;hidc_cap_list=Keyboard/USB, Mouse/USB;port=none",
        "wfd_sec_dex_support": "yes",
        "wfd_sec_dex_mouse_support": "yes",
    }

    def send(self, first, heads=(), body=""):
        if body:
            heads = [*heads, "Content-Type: text/parameters", f"Content-Length: {len(body)}"]
        with self.out:
            self.s.sendall("\r\n".join([first, *heads, "", body]).encode())

    def ask(self, method, to, *heads, body=""):
        self.n += 1
        self.asked[str(self.n)] = method
        self.send(f"{method} {to} RTSP/1.0", [f"CSeq: {self.n}", *heads], body)

    def key(self):
        if self.session:
            self.ask("SET_PARAMETER", self.url, f"Session: {self.session}", body="wfd_idr_request\r\n")

    def run(self):
        try:
            self.talk()
        except Exception as e:
            say("the talk with the phone ended:", repr(e))
        self.over = True

    def talk(self):
        end = time.time() + 20
        while True:
            try:
                self.s = socket.create_connection((HOST, PORT), 3)
                break
            except OSError:
                if time.time() > end:
                    raise
                time.sleep(0.3)
        say("connected")
        self.s.settimeout(None)
        f = self.s.makefile("rb")
        while True:
            raw = f.readline()
            if not raw:
                return say("the phone has ended it")
            if not (line := raw.decode(errors="replace").strip()):
                continue
            h = {}
            while l := f.readline().decode(errors="replace").strip():
                k, _, v = l.partition(":")
                h[k.lower()] = v.strip()
            size = int(h.get("content-length", 0))
            if not 0 <= size <= 65536:
                return say("too much at once")
            body = f.read(size).decode(errors="replace")
            if line.startswith("RTSP/"):
                what = self.asked.pop(h.get("cseq", ""), "?")
                if " 200" not in line:
                    say("refused:", what, line)
                    continue
                if what == "SETUP":
                    self.session = h["session"].split(";")[0]
                    self.ask("PLAY", self.url, f"Session: {self.session}")
                if what == "PLAY":
                    say("PLAYING")
                continue
            method, ok = line.split()[0], [f"CSeq: {h.get('cseq', '0')}"]
            if method == "OPTIONS":
                self.send("RTSP/1.0 200 OK", [*ok, "Public: org.wfa.wfd1.0, GET_PARAMETER, SET_PARAMETER"])
                self.ask("OPTIONS", "*", "Require: org.wfa.wfd1.0")
            elif method == "GET_PARAMETER":
                want = [w.strip() for w in body.split()]
                if want:
                    say("it asks for:", ", ".join(want))
                self.send("RTSP/1.0 200 OK", ok, "".join(f"{w}: {self.HAS.get(w, 'none')}\r\n" for w in want))
            elif method == "SET_PARAMETER":
                self.send("RTSP/1.0 200 OK", ok)
                p = dict(
                    (a.strip(), b.strip()) for a, _, b in (l.partition(":") for l in body.splitlines()) if a.strip()
                )
                say("it sets:", "; ".join(f"{k}={v}" for k, v in p.items()))
                if u := p.get("wfd_presentation_URL"):
                    self.url = u.split()[0]
                q = p.get("wfd_uibc_capability", "").rpartition("port=")[2]
                if q.isdigit():
                    threading.Thread(target=self.hands.open, args=(int(q),), daemon=True).start()
                if p.get("wfd_trigger_method") == "SETUP":
                    self.ask("SETUP", self.url, f"Transport: RTP/AVP/UDP;unicast;client_port={RTP}")
                if p.get("wfd_trigger_method") == "TEARDOWN":
                    return say("the phone stops")
            else:
                self.send("RTSP/1.0 405 Method Not Allowed", ok)


# ---- the window
class Rect(C.Structure):
    _fields_ = [(n, I) for n in "xywh"]


def main():
    # With PipeWire asked directly, the whole sound system works in pieces as long as ours. By PulseAudio's way it would be a quarter of that or less, too short for a busy computer.
    os.environ.setdefault("SDL_AUDIODRIVER", "pipewire,pulseaudio")
    os.environ.setdefault("PULSE_LATENCY_MSEC", "85")
    try:
        S = C.CDLL("libSDL2-2.0.so.0")
    except OSError:
        sys.exit("SDL2 is missing. Install the package libsdl2-2.0-0, or SDL2.")
    hint = fn(S, "SDL_SetHint", I, B, B)
    hint(b"SDL_RENDER_SCALE_QUALITY", b"1")
    hint(b"SDL_VIDEO_X11_NET_WM_BYPASS_COMPOSITOR", b"0")
    hint(b"SDL_APP_NAME", b"Wunoo")
    if fn(S, "SDL_Init", I, C.c_uint32)(0x30) < 0:
        sys.exit("no display")
    QUICK, IDLE = (
        "Wireless display: F9 for the mouse of the phone, F11 fills the screen",
        "Wireless display: click to use it, F9 for the quick mouse",
    )
    BUSY = "Wireless display: Ctrl and Alt together give the mouse back, F9 for the quick mouse"
    win = fn(S, "SDL_CreateWindow", P, B, I, I, I, I, C.c_uint32)(
        (IDLE if CATCH else QUICK).encode(), 0x2FFF0000, 0x2FFF0000, 1280, 720, 0x20 | 0x4 | 0x80
    )
    ren = fn(S, "SDL_CreateRenderer", P, P, I, C.c_uint32)(win, -1, 0)
    title, relative, grab = (
        fn(S, "SDL_SetWindowTitle", None, P, B),
        fn(S, "SDL_SetRelativeMouseMode", I, I),
        fn(S, "SDL_SetWindowKeyboardGrab", None, P, I),
    )
    fn(S, "SDL_SetYUVConversionMode", None, I)(2)
    new_tex, drop, update = (
        fn(S, "SDL_CreateTexture", P, P, C.c_uint32, I, I, I),
        fn(S, "SDL_DestroyTexture", None, P),
        fn(S, "SDL_UpdateYUVTexture", I, P, P, B, I, B, I, B, I),
    )
    clear, copy, present, size_of = (
        fn(S, "SDL_RenderClear", I, P),
        fn(S, "SDL_RenderCopy", I, P, P, P, P),
        fn(S, "SDL_RenderPresent", None, P),
        fn(S, "SDL_GetRendererOutputSize", I, P, P, P),
    )
    wait, push = fn(S, "SDL_WaitEventTimeout", I, P, I), fn(S, "SDL_PushEvent", I, P)
    hands = Hands()
    snd = Sound(S)
    st = Stream(snd, hands)
    talk = Talk(hands)
    note = C.create_string_buffer(struct.pack("I", 0x8000), 64)
    st.wake = lambda: push(note)
    st.want_key = talk.key
    threading.Thread(target=st.run, daemon=True).start()
    threading.Thread(target=st.pictures, daemon=True).start()
    if not ONLY:
        talk.start()
    ev = C.create_string_buffer(64)
    tex = have = None
    held = full = False
    box = (0, 0, 1, 1)
    report = time.time() + 10
    end = time.time() + (SECS or 1e9)
    w, h = I(), I()

    def bye():
        hands.let_go()
        say("window closed")
        if talk.session:
            talk.ask("TEARDOWN", talk.url, f"Session: {talk.session}")
            time.sleep(0.5)

    # The quick pointer looks like the one of DeX, black with a white edge, but it is drawn here at once.
    rows = [k * "#" for k in range(1, 13)] + ["#" * 7, "###.###", "##..###", "#....###", ".....###", "......##"]
    px = {(x + 2, y + 2) for y, r in enumerate(rows) for x, q in enumerate(r) if q == "#"}
    edge = {(x + i, y + j) for x, y in px for i in (-1, 0, 1) for j in (-1, 0, 1)} - px
    bits = C.create_string_buffer(
        b"".join(
            b"\0\0\0\xff" if (x, y) in px else b"\xff" * 4 if (x, y) in edge else bytes(4)
            for y in range(24)
            for x in range(24)
        )
    )
    face = fn(S, "SDL_CreateRGBSurfaceWithFormatFrom", P, P, I, I, I, I, C.c_uint32)(bits, 24, 24, 32, 96, 0x16362004)
    quick = fn(S, "SDL_CreateColorCursor", P, P, I, I)(face, 2, 2)
    usual = fn(S, "SDL_GetDefaultCursor", P)()
    look = fn(S, "SDL_SetCursor", None, P)
    if not hands.catch and quick:
        look(quick)

    def swap():
        hold(False)
        hands.let_go()
        hands.catch = not hands.catch
        hands.new = False
        if hands.catch:
            hands.real()
        look(usual if hands.catch or not quick else quick)
        title(win, (IDLE if hands.catch else QUICK).encode())
        say("mouse:", "the one of the phone" if hands.catch else "the quick one")

    def hold(on):
        nonlocal held
        if on != held:
            held = on
            relative(int(on))
            grab(win, int(on))
            title(win, (BUSY if on else IDLE).encode())
            on or hands.let_go()

    while time.time() < end and not talk.over:
        got = wait(ev, 4 if hands.dx or hands.dy or hands.new else 100)
        redraw = False
        while got:
            k = struct.unpack_from("I", ev)[0]
            if k == 0x100:
                return bye()
            if k == 0x200:
                e = ev.raw[12]
                redraw = True
                if e == 14:
                    return bye()
                if e == 13:
                    hold(False)
                    hands.let_go()
            elif k == 0x300 and struct.unpack_from("i", ev, 16)[0] == 68 and not ev.raw[13]:
                full = not full
                fn(S, "SDL_SetWindowFullscreen", I, P, C.c_uint32)(win, 0x1001 if full else 0)
            elif k in (0x300, 0x301) and struct.unpack_from("i", ev, 16)[0] == 66:
                if k == 0x300 and not ev.raw[13]:
                    swap()
            elif k in (0x300, 0x301) and (held or not hands.catch) and not ev.raw[13]:
                hands.key(struct.unpack_from("i", ev, 16)[0], k == 0x300)
                if hands.catch and hands.mods & 0x11 and hands.mods & 0x04:
                    hold(False)
            elif not hands.catch and k in (0x400, 0x401, 0x402) and have:
                x, y = struct.unpack_from("ii", ev, 20)
                x, y = int((x - box[0]) * have[0] / box[2]), int((y - box[1]) * have[1] / box[3])
                inside = 0 <= x < have[0] and 0 <= y < have[1]
                if inside or hands.held:
                    hands.at = (max(0, min(have[0] - 1, x)), max(0, min(have[1] - 1, y)))
                    hands.new = True
                if k != 0x400 and (inside or hands.held):
                    hands.click(ev.raw[16], k == 0x401)
            elif not hands.catch and k == 0x403:
                x, y = struct.unpack_from("ii", ev, 16)
                hands.turn(y, x)
            elif k == 0x400 and held:
                x, y = struct.unpack_from("ii", ev, 28)
                hands.dx += x
                hands.dy += y
            elif k in (0x401, 0x402):
                b = {1: 1, 3: 2, 2: 4, 8: 8, 9: 16}.get(ev.raw[16], 0)
                if held:
                    hands.button(b, k == 0x401)
                elif k == 0x401 and hands.s:
                    hold(True)
            elif k == 0x403 and held:
                x, y = struct.unpack_from("ii", ev, 16)
                hands.mouse(y, x)
            got = wait(ev, 0) if k != 0x8000 else 0
        if (hands.dx or hands.dy) and time.time() - hands.last >= 0.007:
            hands.mouse()
        if hands.new and time.time() - hands.last >= 0.007:
            hands.point(2)
        with st.lock:
            pic, st.latest = st.latest, None
        if pic:
            if have != pic[:2]:
                if tex:
                    drop(tex)
                tex, have = new_tex(ren, 0x56555949, 1, *pic[:2]), pic[:2]
            (y, ly), (u, lu), (v, lv) = pic[2]
            update(tex, None, y, ly, u, lu, v, lv)
            st.n["shown"] += 1
        if (pic or redraw) and tex:
            size_of(ren, C.byref(w), C.byref(h))
            s = min(w.value / have[0], h.value / have[1])
            a, b = int(have[0] * s), int(have[1] * s)
            box = ((w.value - a) // 2, (h.value - b) // 2, max(1, a), max(1, b))
            clear(ren)
            copy(ren, tex, None, C.byref(Rect(*box)))
            present(ren)
        if time.time() > report:
            n = st.n
            st.zero()
            report += 10
            t = time.time() - n["since"]
            l = sorted(n["late"]) or [0]
            p = max(1, n["pictures"])
            say(
                f"{n['pictures'] / t:.0f} pictures a second, {n['shown'] / t:.0f} shown, {n['bytes'] * 8 / t / 1e6:.1f} Mbit/s, {n['lost']} packets lost, {n['jumps']} jumps to the present, decoding {n['dec'] / p * 1000:.0f} ms, on the way {l[len(l) // 2] * 1000:.0f} ms more than the quickest (worst {l[-1] * 1000:.0f}), complete by {n['ends']}"
            )
            ws = sorted(snd.waits) or [0]
            g = sorted(hands.took)
            say(
                f"sound: {snd.gaps} gaps, {snd.cuts} cuts ({snd.cut} parts), {ws[len(ws) // 2]:.0f} ms wait, the phone left out {n['left'] * 1000:.0f} ms"
                + (
                    f"; from a click to the picture: half within {g[len(g) // 2] * 1000:.0f} ms, quickest {g[0] * 1000:.0f}, slowest {g[-1] * 1000:.0f} ({len(g)} times)"
                    if g
                    else ""
                )
            )
            snd.zero()
            hands.took = []


if __name__ == "__main__":
    main()
