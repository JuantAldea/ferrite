#!/usr/bin/env python3
"""The radiosonde receivers' filters (`urs41::bank::HANDHELD`): each the one that brings the bits back best, by least
squares, out of simulated audio from boards like a measured one. Prints them as the table's rows. Needs numpy.

What a radio does to the audio is `ANSWER`: an RT-950 Pro's to an impulse, UHF chip, data set-up (REG_2B 0x0500), worked
out by least squares from its audio of ten RS41 frames read whole (Dec 29, 2026; it explains 98.2% of their power). Its
low end is close to three first-order high-passes at 754, 183 and 183 Hz (the coupling capacitors), whose corners a
radio's parts move by 20% or so; its top is flat to 2.8 kHz, then 10 dB down at 3.2 and 20 at 3.4.

- `bench`: the same top, and the bench radio's high-passes, 450 and 220 Hz (bench log R16,
  `tools/bench-blade/rxdata.py`'s `hp`).
- `pro`: the measured radio."""
import numpy as np

RATE, BIT, TAPS, REACH, FFT = 24_000, 5, 31, 15, 4096
PRO, BENCH = (754, 183, 183), (450, 220, 15)  # (the last one: what is flat to 0 Hz can't be made of ANSWER)
PARTS = (0.8, 1.0, 1.25)
NOISE, ADC_NOISE = 0.1, 0.008  # of a bit's level: before the radio's filters, and the converter's
PLACES = ((0, 0.15), (1, 0.8), (2, 1.0), (3, 0.8), (4, 0.15))  # a bit's five samples, and how much each one's error counts
LEFT = 4e-4  # keeps the filter from leaning on what is hardly there
# fmt: off
ANSWER = [  # 24 kHz, the greatest 1000
    2, -1, -4, -9, 0, 53, 180, 372, 563, 664, 604, 366, -12, -445, -815, -1000, -926, -623, -222, 109, 259, 217, 53,
    -130, -240, -221, -75, 123, 260, 256, 126, -37, -134, -126, -40, 70, 157, 184, 129, 13, -95, -116, -33, 87, 151,
    125, 46, -20, -48, -46, -21, 29, 92, 121, 74, -27, -100, -78, 17, 99,
]
# fmt: on
HZ = np.fft.rfftfreq(FFT, 1 / RATE)


def sent(bits):
    """The bits as a sonde sends them: through a Gaussian of BT 0.5."""
    fine = 4
    y = np.repeat(bits, BIT * fine)
    width = np.sqrt(np.log(2)) / (2 * np.pi * 0.5) * BIT * fine
    g = np.exp(-np.arange(-60, 61) ** 2 / 2 / width**2)
    return np.convolve(y, g / g.sum(), "same")[fine // 2 :: fine]


def radio(corners, part):
    """A radio's answer by frequency: the measured one with these high-passes, `part` times off, in place of its own."""
    y = np.fft.rfft(np.r_[ANSWER, np.zeros(FFT - len(ANSWER))]) / 1000
    for own, new in zip(PRO, corners):
        y = y * (1j * HZ + own) / (1j * HZ + new * part)
    return y / abs(y).max()


def heard(x, answer, rng):
    n = len(x) + FFT
    hz = np.fft.rfftfreq(n, 1 / RATE)
    y = np.fft.rfft(np.r_[x + rng.normal(0, NOISE, len(x)), np.zeros(FFT)])
    y = y * (np.interp(hz, HZ, answer.real) + 1j * np.interp(hz, HZ, answer.imag))
    return np.fft.irfft(y, n)[: len(x)] + rng.normal(0, ADC_NOISE, len(x))


def shape(corners, rng, bits=15_000):
    all_heard = []
    for part in PARTS:
        b = rng.integers(0, 2, bits) * 2.0 - 1
        all_heard.append((b, heard(sent(b), radio(corners, part), rng)))
    best, k = None, np.arange(20, bits - 40)
    for late in range(6, 44):  # samples from a bit to the middle of the filter
        square, with_bits = LEFT * bits * np.eye(TAPS), np.zeros(TAPS)
        for b, x in all_heard:
            for place, weight in PLACES:
                m = x[(k * BIT + place + late)[:, None] + np.arange(-REACH, REACH + 1)]
                square += weight / len(PARTS) * m.T @ m
                with_bits += weight / len(PARTS) * m.T @ b[k]
        h = np.linalg.solve(square, with_bits)
        if best is None or with_bits @ h > best[0]:
            best = (with_bits @ h, h, late)
    assert best[2] not in (6, 43), "the best place may be further out"
    h = best[1]
    return np.round(h * min(65_500 / abs(h).sum(), 32_767 / abs(h).max())).astype(int)


if __name__ == "__main__":
    for name, corners in (("bench", BENCH), ("pro", PRO)):
        print(f"    // {name}\n    [{', '.join(map(str, shape(corners, np.random.default_rng(1))))}],")
