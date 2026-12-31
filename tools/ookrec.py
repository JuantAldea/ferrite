#!/usr/bin/env python3
"""Record an on/off-keyed remote with an RTL-SDR, and read its pulses.

    python3 tools/ookrec.py listen DIR [--seconds N] [--gain DB] [--centre HZ]
    python3 tools/ookrec.py read FILE.npz ...

`listen` runs rtl_sdr and saves each strong burst it hears as DIR/burst-NN.npz (complex samples around the burst). The
gain is low on purpose: a remote held near the antenna stands out and the neighbours' sensors don't. `read` prints a
burst's carrier frequency, its pulse and gap lengths, and the frames found in them, with no guess about the encoder.

Receive only. A recording holds the remote's code: keep DIR out of the repository.
"""
import argparse
import subprocess
import sys
import time
from pathlib import Path

import numpy as np

RATE = 2_048_000
CENTRE = 434_100_000  # off 433.92, so the tuner's DC spike is not on the remote
STEP = 32  # samples per envelope point: 15.6 us
QUIET_S = 0.15  # a burst ends after this long with nothing


def envelope(iq, step=STEP):
    """Mean power of every `step` samples."""
    n = len(iq) // step * step
    p = iq[:n].real ** 2 + iq[:n].imag ** 2
    return p.reshape(-1, step).mean(axis=1)


def to_iq(raw):
    a = np.frombuffer(raw, np.uint8).astype(np.float32) - 127.5
    iq = (a[0::2] + 1j * a[1::2]) / 127.5
    return iq.astype(np.complex64)


def listen(a):
    out = Path(a.dir)
    out.mkdir(parents=True, exist_ok=True)
    cmd = ["rtl_sdr", "-f", str(a.centre), "-s", str(RATE), "-g", str(a.gain), "-"]
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    block = RATE // 10 * 2  # 0.1 s of I and Q bytes
    end = time.monotonic() + a.seconds
    prev, held, quiet, count, floor = None, [], 0.0, 0, None
    print(f"listening on {a.centre / 1e6:.3f} MHz +-{RATE / 2e6:.2f} MHz, gain {a.gain} dB", flush=True)
    try:
        while time.monotonic() < end:
            raw = p.stdout.read(block)
            if len(raw) < block:
                print("rtl_sdr stopped", flush=True)
                return 1
            iq = to_iq(raw)
            iq = iq - iq.mean()
            env = envelope(iq)
            low = float(np.median(env))
            if not held:
                floor = low if floor is None else 0.9 * floor + 0.1 * low
            hot = np.count_nonzero(env > floor * 10 ** (a.over / 10))
            if hot >= 20:  # 0.3 ms of carrier in 0.1 s
                if not held and prev is not None:
                    held.append(prev)
                held.append(iq)
                quiet = 0.0
            elif held:
                held.append(iq)
                quiet += 0.1
            if held and (quiet >= QUIET_S or len(held) >= 60):
                x = np.concatenate(held)
                count += 1
                f = out / f"burst-{count:02}.npz"
                np.savez(f, iq=x, rate=RATE, centre=a.centre, at=time.time())
                peak = 10 * np.log10(envelope(x).max() / floor)
                print(f"{time.strftime('%H:%M:%S')} {f.name}: {len(x) / RATE:.1f} s, {peak:.0f} dB over the noise", flush=True)
                held, quiet = [], 0.0
            prev = iq
    finally:
        p.terminate()
        p.wait()
    print(f"done, {count} bursts", flush=True)
    return 0


def carrier(iq, rate, centre):
    """The strongest carrier's frequency, from the samples while it is on."""
    env = np.repeat(envelope(iq), STEP)
    on = iq[: len(env)] * (env > env.max() / 4)
    n = 1 << 18
    s = np.zeros(n)
    for i in range(0, max(1, len(on) - n + 1), n):
        seg = on[i : i + n]
        s[: n] += np.abs(np.fft.fft(seg, n)) ** 2
    k = int(np.argmax(s))
    f = np.fft.fftfreq(n, 1 / rate)[k]
    return centre + f, f


def pulses(iq, rate, offset, width=100_000):
    """[(on, us)] of the carrier at `offset`, mixed to 0 and filtered to `width` Hz."""
    t = np.arange(len(iq)) / rate
    x = iq * np.exp(-2j * np.pi * offset * t)
    m = int(rate / width)
    c = np.cumsum(np.concatenate([[0], x]))
    x = (c[m:] - c[:-m]) / m
    env = np.abs(x)[::4]
    hi = np.percentile(env[env > env.max() / 3], 50)
    lo = np.percentile(env, 5)
    up, down = lo + 0.55 * (hi - lo), lo + 0.40 * (hi - lo)
    # hysteresis: a point between the two levels keeps the state before it
    mark = np.where(env > up, 1, np.where(env < down, 0, -1))
    idx = np.where(mark >= 0, np.arange(len(mark)), 0)
    state = mark[np.maximum.accumulate(idx)]
    state[state < 0] = 0
    edges = np.flatnonzero(np.diff(state)) + 1
    ends = np.concatenate([[0], edges, [len(state)]])
    us = 4e6 / rate
    return [(bool(state[s]), (e - s) * us) for s, e in zip(ends[:-1], ends[1:])]


def frames(pl, gap=None):
    """The pulses split at long gaps: a list of [(on us, off us)]. `gap`: what counts as long."""
    ons = [d for on, d in pl if on and d > 40]
    if not ons:
        return []
    if gap is None:
        gap = 3.0 * max(np.percentile(ons, 95), np.median([d for on, d in pl if not on and d > 40] or [0]))
    out, cur, i = [], [], 0
    while i < len(pl) and not pl[i][0]:
        i += 1
    while i < len(pl):
        on = pl[i][1]
        off = pl[i + 1][1] if i + 1 < len(pl) else 1e9
        cur.append((on, off))
        if off > gap:
            out.append(cur)
            cur = []
        i += 2
    if cur:
        out.append(cur)
    return out


def levels(vals, spread=1.35):
    """Values grouped where neighbours differ by more than `spread` times: [(median, count)]."""
    v = np.sort(np.asarray(vals))
    if not len(v):
        return []
    cut = np.flatnonzero(v[1:] / v[:-1] > spread) + 1
    return [(float(np.median(g)), len(g)) for g in np.split(v, cut)]


def read(a):
    for name in a.files:
        d = np.load(name)
        iq, rate, centre = d["iq"], int(d["rate"]), int(d["centre"])
        f, off = carrier(iq, rate, centre)
        clip = np.mean(np.maximum(np.abs(iq.real), np.abs(iq.imag)) > 0.98)
        pl = [p for p in pulses(iq, rate, off)]
        fr = frames(pl)
        print(f"== {name}: carrier {f / 1e6:.4f} MHz, {len(iq) / rate:.2f} s, {clip * 100:.1f}% of samples clipped")
        body = [x for x in fr if len(x) >= 8]
        print("   pulses:", ", ".join(f"{m:.0f} us x{n}" for m, n in levels([p[0] for x in body for p in x])))
        print("   gaps:  ", ", ".join(f"{m:.0f} us x{n}" for m, n in levels([p[1] for x in body for p in x[:-1]])))
        print("   between frames:", ", ".join(f"{m:.0f} us x{n}" for m, n in levels([x[-1][1] for x in body[:-1]])))
        ons = [p[0] for x in body for p in x]
        if not ons:
            print("   no frames")
            continue
        mid = (min(ons) * max(ons)) ** 0.5
        seen = {}
        for x in body:
            k = "".join("1" if p[0] > mid else "0" for p in x)
            seen[k] = seen.get(k, 0) + 1
        for k, n in sorted(seen.items(), key=lambda kv: -kv[1])[: a.top]:
            print(f"   x{n:3} {len(k)} pulses: {k}   (1 = long)")
    return 0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("listen")
    s.add_argument("dir")
    s.add_argument("--seconds", type=float, default=600)
    s.add_argument("--gain", type=float, default=14.4)
    s.add_argument("--centre", type=int, default=CENTRE)
    s.add_argument("--over", type=float, default=15, help="dB over the noise that counts as a carrier")
    s = sub.add_parser("read")
    s.add_argument("files", nargs="+")
    s.add_argument("--top", type=int, default=4)
    a = ap.parse_args()
    return listen(a) if a.cmd == "listen" else read(a)


if __name__ == "__main__":
    sys.exit(main())
