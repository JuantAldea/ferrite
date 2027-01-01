"""gpsclock.py's sums, on made-up sound and reports.

    python3 -m unittest discover -s tools/tests"""
import os
import struct
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
try:
    import numpy as np
    import gpsclock as g
except ImportError:
    np = None

REPORT = """  rate on: {s} s, {b} bytes, {r} runs, longest 540, odd 0, lost 0, slow 1
  edges: sxx {x} sxy {y} sse 1000
  interrupts: sxx {x} sxy {y} sse 90000
  gaps by eighths of a bit: 9 0 0 0 0 0 0 4
  clock: {r} reports, 3 unsure, last -150250 sum {m} variance 900; taken 2, refused 0
  tone: {r} blocks, cut 2, weak 1, level 655, sxx {x} sxy {y}
"""


def sound(ppm, word, seconds, level, noise, seed=1):
    """The chip's tone as the MCU samples it, its crystal `ppm` faster than the MCU's."""
    t = np.arange(int(seconds * g.RATE)) / g.RATE
    f = g.tone_hz(word) * (1 + ppm * 1e-6)
    return level * np.sin(2 * np.pi * f * t + 0.7) + np.random.default_rng(seed).normal(0, noise, len(t)) + 0.01


@unittest.skipUnless(np, "needs numpy")
class Tone(unittest.TestCase):
    def test_ppm(self):
        for ppm in (-21.5, 0.0, 0.09, 33.0):
            for word in g.WORDS:
                level, over, got, err = g.tone(sound(ppm, word, 8, 0.1, 0.02), word)
                self.assertTrue(g.heard(level, over, got, err))
                self.assertAlmostEqual(got, ppm, delta=0.05)
                self.assertAlmostEqual(level, -20, delta=0.5)
                self.assertLess(abs(got - ppm), 5 * err + 0.005)

    def test_weak(self):
        """8 s, as the script listens, of a tone 3 dB under the noise: heard, and right to within what it says."""
        r = g.tone(sound(12.0, g.WORDS[0], 8, 0.01, 0.01), g.WORDS[0])
        self.assertTrue(g.heard(*r), r)
        self.assertLess(abs(r[2] - 12.0), 4 * r[3])
        self.assertLess(r[3], 1)

    def test_samples_lost_at_the_battery_readings(self):
        """Ten samples at 48 kHz gone every 2 s, as on the radio: the same ppm, and still sure of it."""
        for word in g.WORDS:
            f, at, x = g.tone_hz(word) * (1 + 1.95e-6), 0.0, []
            for k in range(5):
                t = at + np.arange(2 * g.RATE) / g.RATE
                x.append(0.5 * np.sin(2 * np.pi * f * t))
                at = t[-1] + 1 / g.RATE + (9 + k % 2) / 48000
            x = np.concatenate(x) + np.random.default_rng(3).normal(0, 1e-3, 10 * g.RATE)
            level, over, ppm, err = g.tone(x, word)
            self.assertTrue(g.heard(level, over, ppm, err))
            self.assertAlmostEqual(ppm, 1.95, delta=0.03)

    def test_noise_is_not_a_tone(self):
        for seed in range(40):
            r = g.tone(sound(0, g.WORDS[0], 1.3, 0, 0.1, seed), g.WORDS[0])
            self.assertFalse(g.heard(*r), (seed, r))

    def test_silence_and_another_tone(self):
        self.assertFalse(g.heard(*g.tone(np.zeros(16000), g.WORDS[0])))
        self.assertFalse(g.heard(*g.tone(sound(0, g.WORDS[1], 1.3, 0.1, 0.001), g.WORDS[0])))

    def test_active_slot(self):
        text = """A  vfo 433.50000 mode=NFM power=low tone=off sql=4 step=25kHz
B* ch 2 "GB3 1.5 mode=AM" 145.60000 mode=FM power=low tone=off sql=6
C  aprs 144.90000 mode=FM power=low tone=off sql=4
"""
        self.assertEqual(g.active_slot(text), ("B", 0, 6))
        self.assertEqual(g.active_slot("A* vfo 433.50000 mode=NFM power=low tone=off sql=4 step=25kHz\n"), ("A", 1, 4))
        for bad in ('A* ch 2 "X" 125.00000 mode=AM power=low tone=off sql=4', "A* vfo 14.20000 mode=USB sql=4", ""):
            with self.assertRaises(RuntimeError):
                g.active_slot(bad)

    def test_blocks_and_gaps(self):
        x = np.arange(-152, 152)

        def block(seq, first, s):
            w = [(int(a) & 0xFFF) | (int(b) & 0xFFF) << 12 for a, b in zip(s[::2], s[1::2])]
            return struct.pack("<HIBB", seq, first, 0, 0) + b"".join(struct.pack("<I", v)[:3] for v in w)

        got = g.unpack([block(7, 1000, x[:152]), block(9, 1000 + 304, x[152:])])
        self.assertEqual(len(got), 456)
        self.assertTrue(np.array_equal(got[:152] * 2048, x[:152]))
        self.assertTrue(np.array_equal(got[152:304], np.zeros(152)))
        self.assertTrue(np.array_equal(got[304:] * 2048, x[152:]))


@unittest.skipUnless(np, "needs numpy")
class Rate(unittest.TestCase):
    def test_reports(self):
        a = g.parse_rate(REPORT.format(s=10, b=5000, r=10, x=10**9, y=10**9, m=-1_500_000))
        b = g.parse_rate(REPORT.format(s=20, b=10000, r=20, x=3 * 10**9, y=-24 * 10**9, m=-3_000_000))
        self.assertEqual((a["slow"], a["navs"], a["gaps"][7], b["bias_sum"], b["on"]), (1, 10, 4, -3_000_000, True))
        self.assertEqual((a["blocks"], a["cuts"], a["weak"], a["level"]), (10, 2, 1, 655))
        older = g.parse_rate(REPORT.replace(" 3 unsure,", "").format(s=10, b=5000, r=10, x=1, y=1, m=-7))
        self.assertEqual((a["unsure"], older["unsure"], older["bias"], older["bias_sum"]), (3, 0, -150250, -7))
        self.assertAlmostEqual(g.slope_ppm(a, b, "edges"), -12.5 / g.BIT * 1e6)
        self.assertIsNone(g.slope_ppm(b, b, "edges"))
        # the tone turns 34.6595 times in a block: 1 ppm of that, in 2^-24 turns
        self.assertAlmostEqual(g.slope_ppm({"tone": (0, 0)}, {"tone": (10**6, round(34.6595 * 2**24))}, "tone"), 1, places=4)
        with self.assertRaises(ValueError):
            g.parse_rate("  refused: a standby test is running\n")
        self.assertTrue(g.failed("  refused: a standby test is running\n"))
        self.assertFalse(g.failed(REPORT.format(s=10, b=5000, r=10, x=10**9, y=10**9, m=0)))

    def test_the_log(self):
        text = """  log: 2 minutes with a fix, 1 dropped (1/10000 ppm)
  120 s: tone 20432 +-35, bits -15623456 +-120 edges, drift -150000 var 900 x58 of 60, 245 C/10
  180 s: tone -9 +-35, bits 123 +-120 irq, drift 0 var 12 x59, -15 C/10
"""
        log, dropped = g.parse_log(text)
        self.assertEqual((len(log), dropped), (2, 1))
        self.assertEqual(log[0], {"at": 120, "tone": 2.0432, "tone_err": 0.0035, "bits": -1562.3456, "bits_err": 0.012,
                                  "edges": True, "drift": -0.5, "var": 900, "navs": 58, "of": 60, "temp": 24.5})
        self.assertEqual((log[1]["edges"], log[1]["temp"], log[1]["navs"], log[1]["of"]), (False, -1.5, 59, 59))  # an older build's
        self.assertEqual(g.parse_log("  log: 0 minutes with a fix, 4 dropped (1/10000 ppm)\n"), ([], 4))
        for bad in (text.replace("2 minutes", "3 minutes"), "  no answer\n"):
            with self.assertRaises(ValueError):
                g.parse_log(bad)

    def test_the_run_outside(self):
        """ferrite-core's gpsclock.rs reads the same file: both find the same error, minute by minute. Without the SDRs' figure
        the 16.369 MHz divider with the drift counted plus is the only steady one near 0."""
        path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "crates", "ferrite-core", "tests", "gps", "outside.txt")
        with open(path, encoding="utf-8") as f:
            text = f.read()
        log, dropped = g.parse_log(text[text.index("  log:"):text.index("sums:")])
        sums = [float(n) for n in text[text.index("sums:") + 5:].split()]
        self.assertEqual((len(log), dropped, len(sums)), (16, 0, 16))
        best = min((v for v in g.verdict(log) if v["spread"] < 0.01), key=lambda v: abs(v["ppm"]))
        self.assertEqual((best["mhz"], best["n"], best["sense"]), (16.369, 1705, 1))
        np.testing.assert_allclose(best["each"], sums, atol=0.0001)
        self.assertAlmostEqual(best["ppm"], 0.0895, delta=0.0002)

    def test_the_whole_chain(self):
        """Three crystals with errors of their own, two of them drifting as they warm up: the 26 MHz one's comes back
        out by the right divider, and the right sense of the module's drift is the steady one without being told."""
        chip = 0.09
        for mhz, over in ((26, 16), (26, 1), (52, 16)):
            n, log = round(mhz * 1e6 / over / 9600), []
            for k in range(8):
                mcu, module = -8.4 + 0.2 * k, 0.35 + 0.05 * k  # ppm fast
                bit_s = n * over / (mhz * 1e6 * (1 + module * 1e-6))
                log.append({"tone": chip - mcu, "bits": (bit_s * 120e6 * (1 + mcu * 1e-6) / g.BIT - 1) * 1e6, "drift": module})
            got = g.verdict(log, known=chip)
            self.assertAlmostEqual(got[0]["ppm"], chip, delta=0.01)
            self.assertEqual(got[0]["sense"], 1)
            self.assertLess(got[0]["spread"], 0.001)
            self.assertEqual(g.verdict(log)[0]["sense"], 1)
            self.assertGreater(min(v["spread"] for v in got if v["sense"] < 0), 0.1)


if __name__ == "__main__":
    unittest.main()
