import argparse
import json
import re
import sys

MAX_BYTES = 64 * 1024
PHASES = ("load", "generate", "score")
TESTS = {
    "mlx": "matching_mlx_calibration_reaps_each_phase_without_delivering_partial_answers",
    "vllm": "a_fixed_container_finishes_and_loses_its_reservation_in_three_phases",
}


def require(ok):
    if not ok:
        raise ValueError("incomplete or inconsistent calibration")


def nanos(raw):
    m = re.fullmatch(r"(0|[1-9][0-9]{0,8})(?:\.([0-9]{1,9}))?(ns|µs|ms|s)", raw)
    require(m)
    whole, fraction, unit = m.groups()
    places = {"ns": 0, "µs": 3, "ms": 6, "s": 9}[unit]
    fraction = fraction or ""
    require(len(fraction) <= places)
    value = int(whole + fraction.ljust(places, "0"))
    require(0 < value < 2**63)
    return value


def records(runtime, raw):
    require(len(raw) <= MAX_BYTES)
    lines = [line.strip() for line in raw.decode("utf-8").splitlines() if line.strip()]
    require(lines and lines[0] == "running 1 test")
    require(re.fullmatch(
        r"test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; "
        r"[0-9]+ filtered out; finished in [0-9]+(?:\.[0-9]+)?s", lines[-1]))
    body = lines[1:-1]
    require(body and body[-1] in ("ok", "."))
    body.pop()
    require(body)
    if body[0].startswith("test "):
        prefix = re.match(r"test [a-z_0-9:]+::" + TESTS[runtime] + r" \.\.\. ", body[0])
        require(prefix)
        body[0] = body[0][prefix.end():]
    return body


def summarize(runtime, raw):
    require(runtime in TESTS)
    rows = records(runtime, raw)
    require(len(rows) == (11 if runtime == "mlx" else 22))
    stream = iter(rows)
    seen = set()
    baseline = []
    samples = []
    threshold = (2 if runtime == "mlx" else 6) * 1_000_000_000
    for index in range(11):
        probe = index >= 2
        phase = PHASES[(index - 2) % 3] if probe else None
        combined = index >= 8
        flag = "true" if combined or index == 1 else "false"
        if runtime == "mlx":
            expression = (rf"mlx phase={phase} combined={flag} elapsed=(\S+) stop=(\S+)"
                          if probe else rf"mlx baseline drain={flag} elapsed=(\S+)")
        else:
            label = f'Some("{phase}")' if probe else "None"
            prepare = re.fullmatch(r"fixed trial (.+) / ([0-9a-f]{64})", next(stream))
            require(prepare and prepare[1] == label and prepare[2] not in seen)
            seen.add(prepare[2])
            expression = f"phase={re.escape(label)} combined={flag} "
            expression += (r"state=Interrupted elapsed=(\S+) stop=Some\((\S+)\)" if probe else
                           r"state=Completed elapsed=(\S+) stop=None")
        match = re.fullmatch(expression, next(stream))
        require(match)
        elapsed = nanos(match[1])
        if not probe:
            baseline.append({"drain": index == 1, "elapsed_ns": elapsed})
            continue
        delay = nanos(match[2])
        require(delay <= elapsed and delay < threshold)
        samples.append({"round": (index - 2) // 3 + 1, "phase": phase,
                        "emergency_stop": combined, "elapsed_ns": elapsed,
                        "observed_stop_ns": delay})
    return {
        "format": "hearth.calibration.v1", "runtime": runtime,
        "baseline": baseline, "samples": samples,
        "observed_max_ns": max(s["observed_stop_ns"] for s in samples),
        "gpu_activity": "unverified", "shutdown_bound_ns": None, "eligible": False,
    }


def main():
    parser = argparse.ArgumentParser(
        description="Read one private phase calibration log from stdin. No release authority.")
    parser.add_argument("runtime", choices=TESTS)
    args = parser.parse_args()
    try:
        result = summarize(args.runtime, sys.stdin.buffer.read(MAX_BYTES + 1))
    except ValueError:
        parser.error("expected one complete calibration test for the selected runtime")
    print(json.dumps(result, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
