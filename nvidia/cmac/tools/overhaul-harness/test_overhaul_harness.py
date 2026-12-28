import json
import os
import tempfile
import unittest

import overhaul_harness as h

A = "39f0e9aeb156a61c"
B = "59b1ba494f18c894"
C = "5ad3a82b1c3cc63a"


class NameTests(unittest.TestCase):
    def test_a_save_files_parts(self):
        self.assertEqual(h.parse_name(A + ".compute.dxil"), (A, "compute", "plain"))
        self.assertEqual(h.parse_name(C + ".pixel.quad.dxil"), (C, "pixel", "quad"))
        self.assertEqual(h.parse_name(A + ".compute.replaced.dxil"), (A, "compute", "replaced"))
        self.assertEqual(h.parse_name(A + ".compute.tuned-00c00000-r3.dxil")[2], "tuned")
        self.assertIsNone(h.parse_name(A + ".compute.cdxil"))
        self.assertIsNone(h.parse_name("notahash.compute.dxil"))
        self.assertIsNone(h.parse_name(A + "+" + B + ".rs.bin"))

    def test_lists_read_hashes_alone(self):
        text = "# C\n0x39F0E9AEB156A61C, %s\n\nnope %s # dup\n" % (B, A)
        self.assertEqual(h.read_list(text), [A, B])

    def test_the_off_arm_never_carries_the_change(self):
        on = h.env_pairs(["CMAC_AMD_OVERHAUL=" + A])
        base = {"PATH": "x", "CMAC_AMD_OVERHAUL": "stale"}
        self.assertEqual(h.arm_env(base, on, False), {"PATH": "x"})
        self.assertEqual(h.arm_env(base, on, True), {"PATH": "x", "CMAC_AMD_OVERHAUL": A})
        with self.assertRaises(ValueError):
            h.env_pairs(["NOEQUALS"])

    def test_the_overhaul_switch_never_leaks_from_the_callers_environment(self):
        base = {"PATH": "x", "CMAC_AMD_OVERHAUL": A, "CMAC_OTHER": "1"}
        # (The baseline sweep: no --on, the caller's switch still set.)
        self.assertEqual(h.arm_env(base, {}, False), {"PATH": "x", "CMAC_OTHER": "1"})
        self.assertEqual(h.arm_env(base, {}, False, ["CMAC_OTHER"]), {"PATH": "x"})
        self.assertEqual(h.arm_env(base, {"CMAC_OTHER": "2"}, True), {"PATH": "x", "CMAC_OTHER": "2"})


class CompareTests(unittest.TestCase):
    def rows(self, a, b):
        return h.compare_maps(a, b, lambda x, y: x == y)

    def test_the_changed_set_and_its_counts(self):
        off = {A + ".compute.dxil": 1, B + ".pixel.dxil": 2, B + ".pixel.quad.dxil": 3, C + ".mesh.dxil": 4,
               A + ".compute.tuned-00c00000.dxil": 5}
        on = dict(off)
        on[B + ".pixel.quad.dxil"] = 30
        on[A + ".compute.tuned-00c00000.dxil"] = 50
        del on[C + ".mesh.dxil"]
        s = h.summarize(self.rows(off, on))
        self.assertEqual(s["changed_programs"], [A, B, C])
        self.assertEqual(s["verdicts"], {"same": 2, "changed": 2, "only_a": 1})
        self.assertEqual(s["detail"], {"changed pixel quad": 1, "changed compute tuned": 1, "only_a mesh plain": 1})
        self.assertEqual(s["tuned"], {"changed": 1})
        self.assertFalse(h.identical(s))
        self.assertTrue(h.identical(h.summarize(self.rows(off, off))))

    def test_g0_fails_on_a_difference_or_a_missing_file_not_on_extras(self):
        run = {A + ".compute.dxil": 1, C + ".pixel.quad.dxil": 2}
        ref = {A + ".compute.dxil": 1}
        g = h.g0_verdict(self.rows(run, ref))
        self.assertEqual((g["pass"], g["same"], g["not_in_ref"]), (True, 1, 1))
        self.assertFalse(h.g0_verdict(self.rows(run, {A + ".compute.dxil": 9}))["pass"])

    def test_g0_judges_the_stock_outputs_alone(self):
        sizes = {"r": 5, "e": 0}
        ref = {A + ".compute.dxil": "r", C + ".pixel.quad.dxil": "r", B + ".pixel.dxil": "e",
               A + ".compute.replaced.dxil": "r", C + ".pixel.lean.dxil": "r", C + ".pixel.lean-quad.dxil": "r"}
        run = {A + ".compute.dxil": "r", C + ".pixel.quad.dxil": "r", B + ".pixel.dxil": "r",
               A + ".compute.tuned-00c00000.dxil": "r"}
        keep_run, keep_ref, counts = h.g0_maps(run, ref, sizes.get)
        self.assertEqual(sorted(keep_ref), [A + ".compute.dxil", C + ".pixel.quad.dxil"])
        self.assertEqual(sorted(keep_run), sorted(keep_ref))
        self.assertEqual((counts["empty_in_ref"], counts["stock_in_ref"]), (1, 2))
        self.assertEqual(counts["set_aside"], {"ref replaced": 1, "ref other": 2, "run tuned": 1})
        g = h.g0_verdict(self.rows(keep_run, keep_ref), counts)
        self.assertEqual((g["pass"], g["same"], g["missing_from_run"], g["stock_in_ref"]), (True, 2, 0, 2))
        self.assertFalse(h.g0_verdict(self.rows(run, dict(ref, **{B + ".pixel.dxil": 1})))["pass"])

    def test_g2_compares_c_with_the_prediction(self):
        self.assertTrue(h.g2_verdict([A, B], None)["pass"])
        g = h.g2_verdict([A, B], [A, C])
        self.assertEqual((g["pass"], g["unexpected"], g["expected_unchanged"]), (False, [B], [C]))
        self.assertTrue(h.g2_verdict([A], [A, C])["pass"])

    def test_files_compare_by_their_bytes(self):
        with tempfile.TemporaryDirectory() as d:
            for side, data in (("a", b"one"), ("b", b"one"), ("c", b"two")):
                os.makedirs(os.path.join(d, side))
                with open(os.path.join(d, side, A + ".compute.dxil"), "wb") as f:
                    f.write(data)
                with open(os.path.join(d, side, A + ".compute.cdxil"), "wb") as f:
                    f.write(data + side.encode())
            _, same = h.compare_dirs(os.path.join(d, "a"), os.path.join(d, "b"), os.path.join(d, "out1"))
            self.assertTrue(h.identical(same), "containers are not compared")
            _, diff = h.compare_dirs(os.path.join(d, "a"), os.path.join(d, "c"), os.path.join(d, "out2"))
            self.assertEqual(diff["changed_programs"], [A])
            with open(os.path.join(d, "out2", "changed.txt"), encoding="utf-8") as f:
                self.assertEqual(h.read_list(f.read()), [A])


class ContractTests(unittest.TestCase):
    def test_a_contract_and_its_verdicts(self):
        c = h.load_contract(json.dumps({"name": "x1", "allow": ["WaveReadLaneFirst"], "expect": [A.upper()]}))
        self.assertEqual((c["verdicts"], c["expect"], c["classes"]), (["IDENTICAL"], [A], "float,math,wave,mem,sync"))
        self.assertIn("--allow", h.opdiff_args(c, "a", "b", "j"))
        self.assertTrue(h.opdiff_pass(c, "IDENTICAL", 0))
        self.assertFalse(h.opdiff_pass(c, "DIFFERENT", 1))
        self.assertFalse(h.opdiff_pass(c, "IDENTICAL", 2), "opdiff's error code never passes")
        with self.assertRaises(ValueError):
            h.load_contract(json.dumps({"alow": []}))


class SweepTests(unittest.TestCase):
    def test_a_start_with_no_end_is_named_and_fails(self):
        text = "\n".join([
            "# cmac pipeline report 1",
            "start\t%s\tCs" % A, "made\t%s\tCs\t70000.0" % A,
            "start\t%s\tPs" % B, "refused\t%s\tPs\t3.0\t0x80070057 bad" % B,
            "start\t%s\tMs" % C,
        ])
        r = h.read_pipeline_report(text)
        self.assertEqual((r["made"], r["refused"], r["open"]), (1, [(B, "Ps", "0x80070057 bad")], [(C, "Ms")]))
        self.assertEqual(r["slowest"][0], (70000.0, A))
        v = h.sweep_verdict(r, 0, False)
        self.assertEqual((v["pass"], v["refused"], v["open"]), (False, 1, 1))
        clean = h.read_pipeline_report("start\t%s\tCs\nmade\t%s\tCs\t5.0\n" % (A, A))
        self.assertTrue(h.sweep_verdict(clean, 0, False)["pass"])
        self.assertFalse(h.sweep_verdict(clean, 0, True)["pass"], "past the timeout")
        self.assertFalse(h.sweep_verdict(clean, 3, False)["pass"], "the process failed")


class RungTests(unittest.TestCase):
    def test_each_rung_takes_the_gates_it_needs(self):
        changed = [A, B, C]
        g3 = {A, B, C}
        g5 = ({A}, {C})  # B not sampled by RGA
        g6 = {A, B, C}
        g7 = {A}
        r = h.rungs(A, changed, g3, g5, g6, g7, hot=[A, B], refs=[{A, B, C}, {A, B}])
        self.assertEqual(r["1"], [A])
        self.assertEqual(r["2"], [A], "B is hot but has no RGA pass or twin pass")
        self.assertEqual(r["3"], [A, B], "C failed RGA; B was not sampled")
        self.assertEqual(r["4"], [A, B])
        r = h.rungs(A, changed, g3, g5, g6, g7, hot=[A], refs=[{A}])
        self.assertEqual((r["4"], r["4_left_out_not_in_every_ref"]), ([A], [B]))

    def test_a_gate_not_run_passes_nothing(self):
        r = h.rungs(A, [A], None, ({A}, set()), {A}, {A}, hot=[A], refs=[{A}])
        self.assertEqual((r["1"], r["2"], r["3"], r["4"]), ([], [], [], []))
        r = h.rungs(A, [A], {A}, None, {A}, {A}, hot=[A], refs=[{A}])
        self.assertEqual(r["3"], [], "rung 3 needs the RGA gate run")
        self.assertEqual(h.rungs(A, [A], {A}, ({A}, set()), {A}, {A}, hot=[A], refs=[])["4"], [], "no reference save: no rung 4")

    def test_g6_passes_only_programs_the_sweep_covered(self):
        s = {"swept": [A, B], "refused_list": [[B, "graphics", "x"]], "open_list": [], "timed_out": False}
        self.assertEqual(h.g6_passed(s), {A})
        self.assertEqual(h.g6_passed({"refused_list": [], "open_list": []}), set(), "no swept list: nothing passes")
        self.assertEqual(h.g6_passed(dict(s, timed_out=True)), set())

    def test_the_rust_table(self):
        self.assertEqual(h.rust_table([A]), "pub const DEFAULT_ARMED: &[u64] = &[\n    0x%s,\n];\n" % A)

    def test_passed_programs_from_pipeline_names(self):
        rows = [{"program": A + "+" + B, "verdict": "PASS"}, {"program": B, "verdict": "FAIL"}, {"program": C, "verdict": "PASS"}]
        self.assertEqual(h.passed_set(rows, "program", lambda r: r["verdict"] == "PASS"), {A, C})


if __name__ == "__main__":
    unittest.main()
