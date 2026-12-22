#!/usr/bin/env python3
"""The builds and variants of tools/mkbtf.sh and tools/mkbinx.sh: the cargo command each asks for
(`python3 -m unittest discover -s tools/tests`). The scripts run in a copy, with a stand-in for cargo that writes down
what it was asked and stops them there: nothing is built.
"""
import os
import shutil
import subprocess
import tempfile
import unittest

TOOLS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")


class Variants(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        d = os.path.join(self.tmp.name, "tools")
        os.makedirs(os.path.join(self.tmp.name, "bin"))
        os.makedirs(d)
        for f in ("mkbtf.sh", "mkbinx.sh"):
            shutil.copy(os.path.join(TOOLS, f), d)
        self.script("tools/target-trim.sh", "exit 0")
        self.script("bin/cargo", 'echo "CARGO $*"; exit 3')

    def script(self, name, body):
        p = os.path.join(self.tmp.name, name)
        with open(p, "w", encoding="utf-8") as f:
            f.write(f"#!/bin/sh\n{body}\n")
        os.chmod(p, 0o755)

    def asked(self, tool, *args):
        """(the exit code, the build's cargo alias, its features, whether the default ones are on)"""
        env = dict(os.environ, PATH=os.path.join(self.tmp.name, "bin") + os.pathsep + os.environ["PATH"])
        r = subprocess.run(["sh", os.path.join(self.tmp.name, "tools", tool), *args], env=env, capture_output=True, text=True)
        said = [l.split()[1:] for l in r.stdout.splitlines() if l.startswith("CARGO ")]
        if not said:
            return r.returncode, None, set(), None
        words = said[0]
        feats = [f for i, w in enumerate(words) if w == "--features" for f in words[i + 1].split(",")]
        self.assertEqual(len(feats), len(set(feats)), words)
        self.assertTrue(all(feats), words)
        rest = [w for i, w in enumerate(words) if i and not w.startswith("--") and words[i - 1] != "--features"]
        self.assertEqual(rest, [], f"a feature lost from its list: {words}")
        return r.returncode, words[0], set(feats), "--no-default-features" not in words

    def test_builds_without_variants(self):
        for args, alias, feats in (((), "fw", set()), (("tx",), "fw", {"tx"}), (("tx-bench",), "fw", {"tx-bench"}),
                                   (("bringup",), "fw-bringup", set()), (("reader",), "fw-reader", set())):
            self.assertEqual(self.asked("mkbtf.sh", *args), (3, alias, feats, True), args)
        for args, alias, feats in (((), "fw", set()), (("receive",), "fw", set()), (("tx",), "fw", {"tx"}),
                                   (("tx-bench",), "fw", {"tx", "cable-log"}), (("bringup",), "fw-bringup", set())):
            self.assertEqual(self.asked("mkbinx.sh", *args),
                             (3, alias, feats | {"radio-rm08", "sat-predict", "line-cmds"}, False), args)
        self.assertEqual(self.asked("mkbinx.sh", "reader"), (3, "fw-reader", {"radio-rm08"}, True))

    def test_no_sat_in_any_order(self):
        """no-sat turns the default features off, wherever it is among the variants, and loses none of theirs."""
        for args, feats in ((("tx", "no-sat"), {"tx"}), (("", "no-sat"), set()),
                            (("tx", "sonde", "no-sat"), {"tx", "sonde"}), (("tx", "no-sat", "sonde"), {"tx", "sonde"}),
                            (("tx-bench", "no-sat", "sonde", "xl"), {"tx-bench", "sonde", "ui-rt950xl"}),
                            (("", "no-sat", "sonde"), {"sonde"})):
            self.assertEqual(self.asked("mkbtf.sh", *args), (3, "fw", feats, False), args)
        base = {"radio-rm08", "line-cmds"}
        for args, feats in ((("tx", "no-sat"), {"tx"}), (("receive", "no-sat"), set()), (("tx", "sonde"), {"tx", "sonde", "sat-predict"}),
                            (("tx", "sonde", "no-sat"), {"tx", "sonde"}), (("tx", "no-sat", "sonde"), {"tx", "sonde"})):
            self.assertEqual(self.asked("mkbinx.sh", *args), (3, "fw", base | feats, False), args)

    def test_refused(self):
        for args in (("reader", "no-sat"), ("restorer", "sonde"), ("tx", "nosat"), ("no-sat",)):
            for tool in ("mkbtf.sh", "mkbinx.sh"):
                code, alias, _, _ = self.asked(tool, *args)
                self.assertEqual((code, alias), (2, None), (tool, args))

    def test_satellites_are_the_only_default(self):
        """no-sat is --no-default-features: a second default feature would go with it."""
        with open(os.path.join(TOOLS, "..", "firmware", "Cargo.toml"), encoding="utf-8") as f:
            self.assertIn('\ndefault = ["sat-predict"]\n', f.read())


if __name__ == "__main__":
    unittest.main()
