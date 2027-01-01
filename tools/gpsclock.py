#!/usr/bin/env python3
"""The radio's 26 MHz crystal against GPS, without the module's 1PPS. A bench build's (tx-bench) only.

    python3 tools/gpsclock.py PORT --start              then take the radio outside, without the computer
    python3 tools/gpsclock.py PORT --read [--known PPM] back inside: what it logged, and the answer
    python3 tools/gpsclock.py PORT [--minutes 5]        both, with the cable in and a view of the sky
    python3 tools/gpsclock.py PORT --tone               indoors: the tone alone, timed by the computer and by the radio

Three crystals, compared two by two, all in the same minute (the radio's drift by tenths of a ppm in one):
- the BK4829s' 26 MHz against the MCU's 8 MHz: the chip's own tone (word x 26 MHz / 2^28), sampled by the MCU at PA2
  (ferrite-core's gpsclock/chip.rs);
- the MCU's 8 MHz against the GPS module's: the module's serial bit rate, timed by the MCU (gpsclock/bits.rs);
- the GPS module's against GPS: what it says itself (NAV-CLOCK).

`--start` turns `gps rate` on. The radio then does it all alone: it powers the GPS module, listens on the active slot
only, is silent, and logs each minute that had a GPS fix throughout. After 30 of them, or an hour and a half, it ends by
itself. The log is in RAM: switching the radio off loses it. No setting is changed and nothing is transmitted; the
active slot has to be on VHF or UHF FM.

The module's baud divider isn't known, so its bit rate fits several; `--known` (the 26 MHz crystal's error, measured
another way) shows which one is right, once. The sense of the module's clock drift shows by itself: with the right one
the minutes agree better.

`--tone` checks the radio's own timing of the tone: the computer first times two tones from the raw sound (a true clock
difference is the same ppm in both), through `bk rxaf` and with the active slot's squelch open, so they are heard from
the speaker; then the radio does. Watch, Battery Save and the squelch go back as they were. Needs numpy.
"""
import argparse
import os
import re
import struct
import sys
import time

import numpy as np

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ferrite_link as fl  # noqa: E402

XTAL, RATE = 26e6, 12_000
BIT = 12_500  # gpsclock/bits.rs: the MCU's counts a bit
PER_PPM = 300_000  # NAV-CLOCK's drift as logged (thousandths), for a ppm: 300 a ppm by the protocol's AID-INI
WORDS = (17_892, 10_893)  # 1733 and 1055 Hz: away from the keypad light's 2 kHz and from mains harmonics
TONE1_ON = 0xA000  # REG_70: tone 1 on, at a gain that stays well under full scale


# ---- The sums ----

def tone_hz(word):
    return word * XTAL / 2**28


def tone(x, word):
    """The chip's tone in `x` (12 kHz samples of the MCU's clock, full scale 1): its level (dB of full scale), how far
    it stands over what is around it (dB), and the 26 MHz crystal less the 8 MHz one, ppm, with its standard error."""
    f0, n = tone_hz(word), len(x)
    t = np.arange(n) / RATE
    z = (x - x.mean()) * np.exp(-2j * np.pi * f0 * t)
    win = np.hanning(n)
    spec = np.abs(np.fft.fft(z * win, 4 * n)) * 2 / win.sum()
    f = np.fft.fftfreq(4 * n, 1 / RATE)
    peak = spec[np.abs(f) <= max(1.0, 3 * RATE / n)].max()
    around = np.sqrt(np.mean(spec[(np.abs(f) > 8) & (np.abs(f) < 80)] ** 2))
    blk = RATE // 50
    slope, err = slope_between_jumps(np.unwrap(np.angle(z[: n // blk * blk].reshape(-1, blk).mean(axis=1))), 0.02)
    ppm = 1e6 / (2 * np.pi * f0)
    return 20 * np.log10(peak + 1e-9), 20 * np.log10((peak + 1e-9) / (around + 1e-9)), slope * ppm, err * ppm


def slope_between_jumps(ph, dt):
    """A phase's slope, one every `dt` s, and its standard error. The radio reads its battery every 2 s on the converter
    that samples PA2, and samples are lost each time (about 10 at 48 kHz, Jan 1, 2027, until that was mended): the phase
    jumps. So the slope common to the stretches between the jumps."""
    step = np.abs(np.diff(ph) - np.median(np.diff(ph)))
    ends = [0, *(np.flatnonzero(step > max(0.05, 9 * np.median(step))) + 1), len(ph)]
    sxx = sxy = left = count = 0.0
    for a, b in zip(ends, ends[1:]):
        if b - a >= 15:
            at, y = np.arange(a, b) * dt, ph[a:b]
            at, y = at - at.mean(), y - y.mean()
            sxx, sxy, left, count = sxx + at @ at, sxy + at @ y, left + y @ y, count + b - a - 1
    if count < 15:
        return 0.0, np.inf  # nothing steady for as long as 0.3 s
    slope = sxy / sxx
    return slope, np.sqrt(max(0.0, left - slope * sxy) / count / sxx)


def heard(level, over, ppm, err):
    """A tone that is really there: 20 dB over its surroundings and within what two crystals can differ."""
    return over > 20 and abs(ppm) < 100 and err < 5


def parse_rate(text):
    """`gps rate`'s six lines."""
    r = {}
    head = re.search(r"rate (on|off): (\d+) s, (\d+) bytes, (\d+) runs, longest (\d+), odd (\d+), lost (\d+), slow (\d+)", text)
    if not head:
        raise ValueError(text.strip())
    r["on"] = head[1] == "on"
    r.update(zip(("secs", "bytes", "runs", "longest", "odd", "lost", "slow"), map(int, head.groups()[1:])))
    for name in ("edges", "interrupts"):
        m = re.search(name + r": sxx (-?\d+) sxy (-?\d+) sse (-?\d+)", text)
        r[name] = tuple(map(int, m.groups()))
    r["gaps"] = list(map(int, re.search(r"eighths of a bit: ([\d ]+)", text)[1].split()))
    m = re.search(r"tone: (\d+) blocks, cut (\d+), weak (\d+), level (\d+), sxx (-?\d+) sxy (-?\d+)", text)
    r.update(zip(("blocks", "cuts", "weak", "level"), map(int, m.groups()[:4])))
    r["tone"] = int(m[5]), int(m[6])
    m = re.search(r"clock: (\d+) reports,(?: (\d+) unsure,)? last (-?\d+) sum (-?\d+) variance (\d+); taken (\d+), refused (\d+)", text)
    r.update(zip(("navs", "unsure", "bias", "bias_sum", "facc", "acks", "nacks"), (int(n or 0) for n in m.groups())))
    return r


def slope_ppm(a, b, name):
    """Between two reports, ppm: how much longer than 1/9600 s the module's bits are by the MCU's clock, or, for
    "tone", the 26 MHz crystal less the 8 MHz one."""
    sxx, sxy = (b[name][k] - a[name][k] for k in (0, 1))
    per = WORDS[0] * XTAL / 2**28 / 50 * 2**24 if name == "tone" else BIT
    return sxy / sxx / per * 1e6 if sxx > 0 else None


def parse_log(text):
    """`gps rate log`: the minutes, rates in ppm, and how many were dropped. Of a minute's `of` clock reports `navs` count, those
    the module was sure of (builds before that was looked at, and tests/gps/outside.txt: all of them)."""
    head = re.search(r"log: (\d+) minutes with a fix, (\d+) dropped", text)
    if not head:
        raise ValueError(text.strip())
    out = []
    for m in re.finditer(r"(\d+) s: tone (-?\d+) \+-(\d+), bits (-?\d+) \+-(\d+) (edges|irq), drift (-?\d+) var (\d+) x(\d+)(?: of (\d+))?, (-?\d+) C/10", text):
        at, tone_, tone_err, bits, bits_err, drift, var, n, of, temp = (int(m[k] or m[9]) for k in (1, 2, 3, 4, 5, 7, 8, 9, 10, 11))
        out.append({"at": at, "tone": tone_ / 1e4, "tone_err": tone_err / 1e4, "bits": bits / 1e4, "bits_err": bits_err / 1e4,
                    "edges": m[6] == "edges", "drift": drift / PER_PPM, "var": var, "navs": n, "of": of, "temp": temp / 10})
    if len(out) != int(head[1]):
        raise ValueError(f"{len(out)} of {head[1]} minutes read: read it again")
    return out, int(head[2])


def dividers(ppm, within=60.0):
    """What the module's bit rate can be: its clock (MHz), the samples a bit and the divider, with how much longer than
    1/9600 s its bits are by design, and what is left of `ppm` then: those left with less than `within`, by size."""
    out = {}
    for mhz in (13, 16.368, 16.369, 26, 32.736, 38.4, 48, 52, 65, 78, 104):
        for over in (1, 8, 16):
            n = round(mhz * 1e6 / over / 9600)
            by_design = (n * over * 9600 / (mhz * 1e6) - 1) * 1e6
            if abs(ppm - by_design) < within:
                left = ((1 + ppm * 1e-6) / (1 + by_design * 1e-6) - 1) * 1e6
                out.setdefault(round(by_design, 3), (left, by_design, mhz, over, n))
    return sorted(out.values(), key=lambda r: abs(r[0]))


def verdict(log, known=None):
    """The 26 MHz crystal's error by GPS from the log's minutes, for each divider and each sense of the module's clock
    drift: dicts with the mean `ppm`, the minutes' `spread`, and which divider and sense. The nearest to `known` first
    when given, else the least spread."""
    out = []
    for _, by_design, mhz, over, n in dividers(np.mean([e["bits"] for e in log])):
        left = [((1 + e["bits"] * 1e-6) / (1 + by_design * 1e-6) - 1) * 1e6 for e in log]
        for sense in (1, -1):
            each = [e["tone"] + b + sense * e["drift"] for e, b in zip(log, left)]
            out.append({"ppm": float(np.mean(each)), "spread": float(np.std(each)), "by_design": by_design, "mhz": mhz,
                        "over": over, "n": n, "sense": sense, "each": each})
    return sorted(out, key=lambda r: abs(r["ppm"] - known) if known is not None else r["spread"])


# ---- The radio ----

def failed(out):
    """Whether the radio's answer says no (a report's own "refused 0" doesn't)."""
    return "refused:" in out or "invalid" in out or "not in this build" in out


class Bench:
    def __init__(self, port):
        self.r = fl.Radio(port, name=b"gpsclock.py")
        self.link = self.r.link
        self.put_back, self.fast = [], False

    def cmd(self, line):
        out = self.r.cmd(line)
        if failed(out):
            raise RuntimeError(f"{line}: {out.strip()}")
        return out

    def setting(self, path, want):
        """A setting for the test, and the user's own noted to put back."""
        was = re.search(re.escape(path) + r" [^:]+: (.+?)(?: \(not the default\))?\s*$", self.cmd(f"get {path}"))[1]
        if was != want:
            self.put_back.append(f"set {path} {was}")
            self.cmd(f"set {path} {want}")

    def read(self, chip, reg):
        return int(re.search(r"= 0x([0-9A-F]{4})", self.cmd(f"bk {chip} {reg:02X}"))[1], 16)

    def write(self, chip, reg, val):
        self.cmd(f"bk {chip} {reg:02X} {val:04X}")

    def rate_to(self, baud):
        if getattr(self.link.p, "ser", None) is None:
            return
        self.link.ok(fl.BAUD, struct.pack("<I", baud))
        time.sleep(0.05)
        self.link.p.baud(baud)
        self.link.hello()  # within 1 s, or the radio goes back (LINK-11)
        self.fast = baud > 115_200

    def listen(self, seconds, chip=None, regs=None):
        """PA2's sound, and how often the radio's own logic had changed one of `regs` (each put right again)."""
        for reg, val in (regs or {}).items():
            if (seen := self.read(chip, reg)) != val:
                raise RuntimeError(f"REG_{reg:02X} of chip {chip} reads {seen:04X}, not the {val:04X} written")
        self.link.raw.clear()
        s, rest = self.link.ask(fl.AUDIO, b"\x02")
        if s != 0:
            raise RuntimeError(f"raw audio: {fl.why(s, rest)} (a bench build's only)")
        got, t0, looked, fixed = [], time.time(), time.time(), 0
        try:
            while time.time() - t0 < seconds + 0.2:
                self.link.answers()
                if time.time() - looked > 0.5:
                    for reg, val in (regs or {}).items():
                        if self.read(chip, reg) != val:
                            self.write(chip, reg, val)
                            fixed += 1
                    self.link.send(fl.AUDIO, b"\x02")  # keeps the stream going (LINK-13.5)
                    looked = time.time()
                time.sleep(0.002)
            self.link.answers()
            got = [bytes(p) for p in self.link.raw]
        finally:
            self.link.ok(fl.AUDIO, b"\x00")
            self.link.raw.clear()
        return unpack(got), fixed

    def try_tone(self, chip, word, seconds):
        """The tone (`word` 0: off) for so long: what [`tone`] makes of it, and how often the radio put it out."""
        regs = {0x70: TONE1_ON if word else 0, 0x71: word or WORDS[0]}
        for reg, val in regs.items():
            self.write(chip, reg, val)
        time.sleep(0.05)
        x, fixed = self.listen(seconds, chip, regs)
        return (*tone(x[RATE // 5 :], word or WORDS[0]), fixed)

    def undo(self):
        while self.put_back:
            line = self.put_back.pop()
            try:
                self.cmd(line)
            except Exception as e:  # noqa: BLE001 (the next one still goes back)
                print(f"NOT put back: {line} ({e})")

    def close(self):
        self.undo()
        self.r.close()


def unpack(payloads):
    """AUDIO_RAW payloads (LINK-13.9) into samples, full scale 1; what was lost stays silent, so time keeps."""
    at, out, base = 0, [], None
    for p in payloads:
        _, first = struct.unpack("<HI", p[:6])
        b = np.frombuffer(p[8 : 8 + (len(p) - 8) // 3 * 3], np.uint8).reshape(-1, 3).astype(np.int32)
        w = b[:, 0] | b[:, 1] << 8 | b[:, 2] << 16
        s = np.stack([w & 0xFFF, w >> 12], axis=1).ravel()
        base = first if base is None else base
        gap = (first - base - at) & 0xFFFFFFFF
        if 0 < gap < RATE * 60:
            out.append(np.zeros(gap))
            at += gap
        out.append(np.where(s & 0x800, s - 0x1000, s) / 2048)
        at += len(s)
    if not out:
        raise RuntimeError("no sound from the radio")
    return np.concatenate(out)


def active_slot(text):
    """`slot`'s lines: the active slot, its chip (0 VHF, 1 UHF) and its squelch."""
    m = re.search(r"^([ABC])\*.* (\d+)\.\d{5} mode=(\S+).* sql=(\d)", text, re.M)
    if not m or not m[3].endswith("FM") or not 100 <= int(m[2]) < 600:
        raise RuntimeError("the active slot has to be on VHF or UHF FM")
    return m[1], int(int(m[2]) >= 300), int(m[4])


def tone_test(b):
    """The receiver's noise, two tones of 8 s, then the tone off. The 26 MHz crystal less the 8 MHz one, or None."""
    slot, chip, sql = active_slot(b.cmd("slot"))
    b.put_back += [f"slot {slot} sql {sql}", "bk rxaf off"]
    b.cmd(f"slot {slot} sql 0")
    was = {r: b.read(chip, r) for r in (0x70, 0x71)}
    b.rate_to(230_400)
    try:
        b.write(chip, 0x70, 0)
        time.sleep(0.5)
        x, _ = b.listen(0.8)
        noise = 20 * np.log10(x.std() + 1e-9)
        print(f"  the receiver's noise: {noise:.0f} dB of full scale")
        if noise < -45:
            raise RuntimeError("no receiver noise at the audio input: the listening doesn't work, so this says nothing about the tone")
        b.cmd("bk rxaf 2000")
        time.sleep(0.2)
        got = []
        for w in WORDS:
            r = b.try_tone(chip, w, 8)
            route = b.read(chip, 0x47)
            if route != 0x6242:
                raise RuntimeError(f"the audio route reads {route:04X}, not 6242: the radio changed it")
            level, over, ppm, err, fixed = r
            if not heard(level, over, ppm, err):
                print(f"  {tone_hz(w):.1f} Hz: not heard ({over:.0f} dB over its surroundings, {ppm:+.1f} ppm +- {err:.1f})")
                return None
            print(f"  {tone_hz(w):.1f} Hz at {level:.0f} dB: {ppm:+.4f} ppm +- {err:.4f} ({over:.0f} dB over its surroundings)"
                  + (f"; the radio changed it {fixed} times" if fixed else ""))
            got.append(r)
        off = b.try_tone(chip, 0, 1.5)[:4]
        print(f"  tone off: {off[0]:.0f} dB" + (": STILL THERE, so it isn't the chip's tone" if heard(*off) else ""))
        if heard(*off) or abs(got[0][2] - got[1][2]) > 0.05 + 3 * (got[0][3] + got[1][3]):
            print("  the two tones disagree, or stay with the tone off: not a clock difference")
            return None
        weight = [1 / g[3] ** 2 for g in got]
        return sum(g[2] * k for g, k in zip(got, weight)) / sum(weight)
    finally:
        for reg, val in was.items():
            b.write(chip, reg, val)
        b.rate_to(115_200)


def start(b):
    """`gps rate` on, and seen to time the tone: the radio needs nothing more."""
    slot, _, _ = active_slot(b.cmd("slot"))
    b.cmd("gps rate on")
    time.sleep(7)  # a stretch of the tone is 5 s
    r = parse_rate(b.cmd("gps rate"))
    ppm = slope_ppm({"tone": (0, 0)}, r, "tone")
    if ppm is None:
        b.cmd("gps rate off")
        raise RuntimeError(f"the radio doesn't hear its own tone on slot {slot} (level {r['level']} of 2048): not started")
    print(f"the radio times its own tone (level {r['level']} of 2048): 26 MHz crystal less the 8 MHz one {ppm:+.2f} ppm, {r['cuts']} jumps")


def show(r):
    """One line on how it stands."""
    print(f"  {r['secs']:4d} s: {r['bytes']} bytes, {r['runs']} bursts, {r['navs']} clock reports, {r['unsure']} unsure; tone {r['blocks'] / 50:.0f} s, {r['cuts']} jumps, {r['weak']} weak")


def answer(b, known):
    """The log read and worked out."""
    r = parse_rate(b.cmd("gps rate"))
    if not r["secs"]:
        raise RuntimeError("nothing was measured: --start first (switching the radio off loses the log)")
    log, dropped = parse_log(b.cmd("gps rate log"))
    print("still running:" if r["on"] else "ended:")
    show(r)
    print(f"  longest burst {r['longest']}, gaps by eighths of a bit {r['gaps']}, edges that didn't fit {r['odd']}, bytes lost {r['lost']}, clock changed {r['slow']}")
    print(f"  settings the module took {r['acks']}, refused {r['nacks']}")
    print(f"{len(log)} minutes with a GPS fix, {dropped} dropped")
    if not log:
        print("no answer without a minute with a fix" + ("" if r["navs"] else "; the module never reported its clock"))
        return
    for e in log:
        print(f"  {e['at']:4d} s {e['temp']:5.1f} C: tone {e['tone']:+.3f} +- {e['tone_err']:.3f}, bits {e['bits']:+.3f} +- {e['bits_err']:.3f} ppm long"
              + ("" if e["edges"] else " (by the interrupts only)") + f", module's drift {e['drift']:+.3f} (variance {e['var'] / 1000:.3f}, {e['navs']} of {e['of']} reports sure)")
    got = verdict(log, known)
    if not got:
        print(f"no divider known here gives bits {np.mean([e['bits'] for e in log]):+.1f} ppm long")
        return
    print("the 26 MHz crystal by GPS, for each divider the module may use" + (f", the nearest to {known:+.2f} first:" if known is not None else ", the steadiest first:"))
    for v in got[:8]:
        print(f"  {v['ppm']:+8.3f} ppm, minutes within {v['spread']:.3f}: {v['mhz']} MHz / {v['over']} / {v['n']}, drift counted {'+' if v['sense'] > 0 else '-'}")


def both_tones(b):
    """`--tone`: the computer's timing, then at once the radio's own."""
    b.setting("0 1 1", "Off")
    b.setting("0 7 7 1", "Off")
    time.sleep(0.5)
    t = tone_test(b)
    if t is None:
        return
    print(f"26 MHz crystal less the 8 MHz one, by the computer: {t:+.3f} ppm")
    b.undo()  # the squelch and the route: the radio sees to them itself
    try:
        b.cmd("gps rate on")
        time.sleep(17)
        r = parse_rate(b.cmd("gps rate"))
    finally:
        b.cmd("gps rate off")
    ppm = slope_ppm({"tone": (0, 0)}, r, "tone")
    if ppm is None:
        print(f"the radio itself timed nothing (level {r['level']} of 2048, {r['weak']} blocks too weak)")
    else:
        print(f"by the radio itself: {ppm:+.3f} ppm over {r['blocks'] / 50:.0f} s, {r['cuts']} jumps (a battery reading, every 2 s, may make one)")


def with_the_cable(b, minutes, known):
    """Started, watched and worked out with the cable in."""
    start(b)
    try:
        began = time.time()
        while time.time() - began < minutes * 60:
            time.sleep(min(20, max(0.5, minutes * 60 - (time.time() - began))))
            show(parse_rate(b.cmd("gps rate")))
        answer(b, known)
    finally:
        b.cmd("gps rate off")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("port")
    how = ap.add_mutually_exclusive_group()
    how.add_argument("--start", action="store_true", help="start it, then take the radio outside without the computer")
    how.add_argument("--read", action="store_true", help="read what it logged, and end it")
    how.add_argument("--tone", action="store_true", help="the tone alone, indoors: the computer's timing beside the radio's")
    ap.add_argument("--minutes", type=float, default=5, help="without --start or --read: how long with the cable in (default 5)")
    ap.add_argument("--known", type=float, metavar="PPM", help="the 26 MHz crystal's error, measured another way: picks the module's divider")
    a = ap.parse_args()
    b = Bench(a.port)
    if not b.r.bench:
        b.r.close()
        sys.exit("this needs a bench build (tx-bench)")
    ok = True
    try:
        if a.tone:
            both_tones(b)
        elif a.start:
            start(b)
            print("Started. Unplug the radio and take it outside, switched on, where it sees the sky; don't transmit.\n"
                  "MENU 0 6 2 shows the fix. Ten minutes after that is enough. Then plug it in again and use --read.")
        elif a.read:
            answer(b, a.known)
            b.cmd("gps rate off")  # the log stays until the next start or power-off
        else:
            with_the_cable(b, a.minutes, a.known)
    except (RuntimeError, ValueError, fl.RadioError) as e:
        print(f"stopped: {e}")
        ok = False
    finally:
        b.close()
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
