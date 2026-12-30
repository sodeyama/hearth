"""Read the retained evidence of a trusted, successful local writer test."""

import hashlib
import json
import os
import re
import stat
from datetime import datetime, timezone
from pathlib import Path

from trial_slot import Return, fingerprint, ordered


def _require(test):
    if not test:
        raise ValueError("incomplete or mismatched trial evidence")


def _read(directory, name):
    path = directory / name
    before = path.lstat()
    _require(stat.S_ISREG(before.st_mode) and before.st_nlink == 1
             and before.st_uid == os.geteuid() and not before.st_mode & 0o077
             and 0 < before.st_size <= 65536)
    with path.open("rb") as stream:
        _require(os.path.samestat(before, os.fstat(stream.fileno())))
        data = stream.read(65537)
    _require(len(data) == before.st_size)
    return data


def _millis(stamp):
    _require(type(stamp) is str and re.fullmatch(
        r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]{1,9})?(Z|[+-][0-9]{2}:[0-9]{2})", stamp))
    timestamp = re.sub(r"\.([0-9]+)", lambda m: "." + (m[1] + "000000")[:6], stamp)
    then = datetime.fromisoformat(timestamp.replace("Z", "+00:00"))
    delta = then - datetime(1970, 1, 1, tzinfo=timezone.utc)
    return (delta.days * 86400 + delta.seconds) * 1000 + delta.microseconds // 1000


def _hex(data):
    _require(type(data) is list and len(data) == 32
             and all(type(byte) is int and 0 <= byte <= 255 for byte in data))
    value = bytes(data).hex()
    _require(fingerprint(value))
    return value


def _terminal(record):
    fields = ["hearth/container/exit/v1", record["id"], record["image"],
              record["binding"], record["started"], record["finished"]]
    _require(all(type(v) is str and v for v in fields))
    sections = [s.encode("utf-8") for s in fields] + [bytes([record["code"]]), b"\0"]
    return hashlib.sha256(b"".join(len(s).to_bytes(8, "big") + s for s in sections)).hexdigest()


def read_return(directory, digest, grant, unit, completed):
    """Supply the digest from the matching trusted test log after exit zero."""
    try:
        return _load(Path(directory), digest, grant, unit, completed)
    except (KeyError, OSError, OverflowError, RecursionError, TypeError, ValueError):
        raise ValueError("incomplete or mismatched trial evidence") from None


def _load(directory, digest, grant, unit, completed):
    meta = directory.lstat()
    _require(directory.is_absolute() and directory.resolve() == directory
             and stat.S_ISDIR(meta.st_mode) and meta.st_uid == os.geteuid()
             and not meta.st_mode & 0o077 and fingerprint(unit)
             and fingerprint(digest) and type(completed) is bool)
    raw = _read(directory, "trial.json")
    _require(hashlib.sha256(raw).hexdigest() == digest)
    doc = json.loads(raw)
    _require(doc["version"] == 1 and doc["allocation"] == json.loads(grant.encode()))
    terminal = doc["terminal"]
    _require(terminal["id"] == unit)
    original = _read(directory, f"exit-{unit}.json")
    _require(hashlib.sha256(original).hexdigest() == doc["terminal_sha256"]
             and json.loads(original) == terminal)
    _require(terminal["oom"] is False
             and type(terminal["code"]) is int
             and terminal["code"] == (0 if completed else 137))
    receipt = doc["receipt"]
    exit_record = receipt["exit"]
    target = exit_record["target"]
    ticket = target["reservation"]
    signed = doc["handback"]
    _require(signed["version"] == 1 and re.fullmatch("ed25519:[0-9a-f]{128}", signed["signature"]))
    handback = signed["body"]
    _require(_hex(ticket["pool"]["physical"]) == grant.pool
             and fingerprint(doc["reservation"]) and doc["reservation"] == handback["reservation"]
             and _hex(target["unit"]) == unit == handback["unit"]
             and exit_record["ending"] == "Reaped"
             and _terminal(terminal) == _hex(exit_record["proof"]) == handback["exit"]
             and _hex(target["attempt"]) == handback["grant"]
             and _hex(receipt["confirmation"]) == handback["confirmation"]
             and handback["ending"] == ("finished" if completed else "interrupted")
             and (fingerprint(handback["result"]) if completed else handback["result"] == ""))
    exit_ms = _millis(terminal["finished"])
    checked = doc["handback_checked_ms"]
    observed = doc["exit_observed_ms"]
    busy = doc["activity_ms"]
    returned = doc["returned_ms"]
    accepted, stopped = doc["accepted_ms"], doc["stop_ms"]
    _require(ordered(grant.begins_ms, ticket["begins_ms"], _millis(terminal["started"]),
                     busy, exit_ms, observed, checked, returned, ticket["ends_ms"], grant.ends_ms)
             and busy < exit_ms and returned < ticket["ends_ms"])
    if completed:
        _require(accepted is None and stopped is None)
    else:
        _require(ordered(busy, accepted, stopped, exit_ms) and stopped < exit_ms)
    return Return(grant.allocation, unit, busy, exit_ms, checked, returned,
                  completed, observed, accepted, stopped)
