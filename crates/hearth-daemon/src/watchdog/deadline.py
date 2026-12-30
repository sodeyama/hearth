import io
import json
import os
import select
import signal
import struct
import sys
import time


def arm_deadline():
    second = 1_000_000_000
    margin = 20_000_000
    tick = {
        "darwin": "CLOCK_MONOTONIC",
        "linux": "CLOCK_BOOTTIME",
    }[sys.platform]
    clock = getattr(time, tick)
    prefix = bytearray()
    until = time.clock_gettime_ns(clock) + 10 * second
    while len(prefix) < 16:
        left = until - time.clock_gettime_ns(clock)
        if left <= 0 or not select.select([0], [], [], left / second)[0]:
            sys.exit(1)
        data = os.read(0, 16 - len(prefix))
        if not data:
            sys.exit(1 if prefix else os.EX_NOINPUT)
        prefix.extend(data)
    stop, wall = struct.unpack(">QQ", prefix)

    def remaining():
        a = stop - time.clock_gettime_ns(clock)
        b = wall - time.time_ns()
        if abs(a - b) > margin or min(a, b) <= 0 or max(a, b) > 60 * second:
            sys.exit(1)
        return min(a, b)

    if signal.getitimer(signal.ITIMER_REAL) != (0.0, 0.0):
        sys.exit(1)
    signal.signal(signal.SIGALRM, signal.SIG_DFL)
    signal.pthread_sigmask(signal.SIG_UNBLOCK, [signal.SIGALRM])
    budget = remaining() - margin
    if budget <= 0:
        sys.exit(1)
    signal.setitimer(signal.ITIMER_REAL, budget / second)
    armed, interval = signal.getitimer(signal.ITIMER_REAL)
    if interval != 0 or not 0 < armed * second <= remaining():
        sys.exit(1)
    request = sys.stdin.buffer.readline()
    if not request.endswith(b"\n"):
        sys.exit(1)
    try:
        if not isinstance(json.loads(request), dict):
            sys.exit(1)
    except (ValueError, RecursionError):
        sys.exit(1)
    sys.stdin = io.TextIOWrapper(io.BytesIO(request), encoding="utf-8")
    remaining()


arm_deadline()
