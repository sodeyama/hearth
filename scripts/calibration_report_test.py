import json
import subprocess
import sys
import unittest
from pathlib import Path

from calibration_report import LOSSES, MAX_BYTES, PHASES, TESTS, nanos, summarize


def sample(runtime):
    lines = ["running 1 test"]
    for i, phase in enumerate([None, None] + ["load", "generate", "score"] * 3):
        flag = "true" if i in (1, 8, 9, 10) else "false"
        if runtime == "mlx":
            if phase:
                lines.append(f"mlx phase={phase} combined={flag} elapsed=500ms stop=1.42ms")
            else:
                lines.append(f"mlx baseline drain={flag} elapsed=2s")
        else:
            tag = "None" if phase is None else f'Some("{phase}")'
            lines += [f"fixed trial {tag} / {i + 1:064x}",
                      f"phase={tag} combined={flag} " + (
                          "state=Interrupted elapsed=4s stop=Some(1.25s)" if phase else
                          "state=Completed elapsed=7s stop=None")]
    lines[1] = f"test text::local::{TESTS[runtime]} ... " + lines[1]
    lines += ["ok", "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; "
                    "10 filtered out; finished in 15.21s"]
    return ("\n".join(lines) + "\n").encode()


class Calibration(unittest.TestCase):
    def test_two_baselines_and_three_rounds_with_separate_stop_causes(self):
        for runtime, longest in (("mlx", 1420000), ("vllm", 1250000000)):
            original = sample(runtime)
            report = summarize(runtime, original)
            self.assertEqual(report["observed_max_ns"], longest)
            self.assertFalse(report["eligible"])
            self.assertEqual(report["gpu_activity"], "unverified")
            self.assertIsNone(report["shutdown_bound_ns"])
            self.assertEqual([row["drain"] for row in report["baseline"]], [False, True])
            self.assertEqual([row["phase"] for row in report["samples"]],
                             ["load", "generate", "score"] * 3)
            self.assertEqual([row["emergency_stop"] for row in report["samples"]],
                             [False] * 6 + [True] * 3)
            quiet = original.replace(b"ok\n", b".\n")
            quiet = quiet.replace(f"test text::local::{TESTS[runtime]} ... ".encode(), b"")
            self.assertEqual(summarize(runtime, quiet), report)
            self.assertNotIn(f"{3:064x}", json.dumps(report))

    def test_only_exact_durations_are_convertible(self):
        for text, expected in [("1ns", 1), ("9.002µs", 9002), ("1.123456789s", 1123456789)]:
            self.assertEqual(nanos(text), expected)
        for text in ("0s", "-1s", "2.01ns", "1.0000001ms", "3e4s", "NaNs", "2m", "+4s"):
            with self.assertRaises(ValueError):
                nanos(text)

    def test_inconsistent_phases_or_unconfirmed_exits_are_rejected(self):
        for runtime in TESTS:
            data = sample(runtime)
            for broken in (data[:-52], data + data, b"\xff" + data, b" " * MAX_BYTES + data,
                           b"stop=1ms\n" + data, b"running 1 test\n" + data,
                           data.replace(b"generate", b"score", 1),
                           data.replace(b"combined=true", b"combined=false"),
                           data.replace(b"1 passed", b"0 passed"),
                           data.replace(b"0 ignored", b"1 ignored")):
                with self.assertRaises(ValueError):
                    summarize(runtime, broken)
        for key, value in [(b"Interrupted", b"Unconfirmed"), (b"1.25s", b"6s"),
                           (f"{4:064x}".encode(), f"{2:064x}".encode())]:
            with self.assertRaises(ValueError):
                summarize("vllm", sample("vllm").replace(key, value, 1))
        for delay in (b"2s", b"501ms"):
            with self.assertRaises(ValueError):
                summarize("mlx", sample("mlx").replace(b"1.42ms", delay, 1))

    def test_cli_rejects_the_wrong_log_without_echoing_private_content(self):
        exe = [sys.executable, "-B", str(Path(__file__).with_name("calibration_report.py")), "mlx"]
        good = subprocess.run(exe, input=sample("mlx"), check=True, capture_output=True)
        self.assertEqual(json.loads(good.stdout), summarize("mlx", sample("mlx")))
        bad = subprocess.run(exe, input=sample("vllm") + b"private", capture_output=True)
        self.assertTrue(bad.returncode)
        self.assertEqual(bad.stdout, b"")
        self.assertNotIn(b"private", bad.stderr)


def loss_log(mode):
    cause, test = LOSSES[mode]
    lines = ["running 1 test"]
    for i in range(9):
        if cause == "Clock":
            trial, phase = 1 + i // 3, PHASES[i % 3]
            lines.append(f"mlx clock stalled trial={trial} phase={phase} "
                         f"dispatch={20 - i}ms recovered={i + 1}ms")
        else:
            trial, phase = 1 + i % 3, PHASES[i // 3]
            delay = "10s" if cause == "Stalled" else "55ms"
            lines.append(f"local authority loss={cause} trial={trial} phase={phase} "
                         f"reaped={delay} discarded_bytes=0")
    lines[1] = f"test text::supervised::tests::{test} ... " + lines[1]
    lines += ["ok", "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; "
                   "326 filtered out; finished in 135.03s"]
    return ("\n".join(lines) + "\n").encode()


class Supervision(unittest.TestCase):
    def test_each_failure_keeps_its_own_reference_point(self):
        for mode in LOSSES:
            with self.subTest(mode=mode):
                result = summarize(mode, loss_log(mode))
                self.assertEqual(result["mode"], mode)
                self.assertFalse(result["eligible"])
                self.assertIsNone(result["shutdown_bound_ns"])
                self.assertEqual(result["gpu_activity"], "unverified")
                samples = result["samples"]
                self.assertEqual(len(samples), 9)
                self.assertEqual([r["phase"] for r in samples].count("load"), 3)
                if mode == "mlx-clock":
                    self.assertEqual(result["interval"], "after_stall_ns")
                    for i, row in enumerate(samples):
                        self.assertEqual(row["before_stall_ns"], (20 - i) * 1_000_000)
                        self.assertEqual(row["after_stall_ns"], (1 + i) * 1_000_000)
                    self.assertEqual(result["observed_max_ns"], 9_000_000)
                else:
                    self.assertEqual(result["interval"], "until_reap_ns")
                    expected = 10_000_000_000 if mode == "mlx-parent" else 55_000_000
                    self.assertEqual(result["observed_max_ns"], expected)

    def test_no_relabelled_missing_or_duplicate_sample(self):
        for mode in LOSSES:
            data = loss_log(mode)
            for broken in (data + data, data.replace(b"trial=2", b"trial=1", 1),
                           data.replace(b"generate", b"load", 1),
                           data.replace(b"trial=1", b"trial=2", 1)):
                with self.assertRaises(ValueError):
                    summarize(mode, broken)
            for other in LOSSES.keys() | TESTS.keys():
                if mode != other:
                    with self.assertRaises(ValueError):
                        summarize(other, data)
        for old, new in [(b"bytes=0", b"bytes=1"), (b"55ms", b"3s"), (b"Input", b"Both")]:
            with self.assertRaises(ValueError):
                summarize("mlx-input", loss_log("mlx-input").replace(old, new, 1))


if __name__ == "__main__":
    unittest.main()
