"""Exercise retention and independent readback without a GPU."""

import hashlib
import json
import tempfile
import unittest
from pathlib import Path

from trial_evidence import _terminal, read_return
from trial_slot import Grant, digest

PIN = Grant(*(digest(n) for n in range(6)), 10, 200)
UNIT = digest("writer")


def record(completed):
    terminal = {"id": UNIT, "image": "fixed", "binding": digest("binding"),
                "started": "1970-01-01T00:00:00.030Z",
                "finished": "1970-01-01T00:00:00.068239456Z",
                "code": 0 if completed else 137, "oom": False}
    body = {"grant": digest("attempt"), "unit": UNIT, "reservation": digest("reservation"),
            "ending": "finished" if completed else "interrupted",
            "result": digest("reply") if completed else "",
            "exit": _terminal(terminal), "confirmation": digest("confirmation")}

    def array(s):
        return list(bytes.fromhex(s))

    ticket = {"pool": {"physical": array(PIN.pool)}, "begins_ms": 20, "ends_ms": 160}
    target = {"reservation": ticket, "unit": array(UNIT), "attempt": array(body["grant"])}
    receipt = {"confirmation": array(body["confirmation"]),
               "exit": {"proof": array(body["exit"]), "target": target, "ending": "Reaped"}}
    raw = json.dumps(terminal, separators=(",", ":")).encode("ascii")
    signed = {"version": 1, "signature": "ed25519:" + "12" * 64, "body": body}
    return {"version": 1, "allocation": json.loads(PIN.encode()), "terminal": terminal,
            "terminal_sha256": hashlib.sha256(raw).hexdigest(), "reservation": body["reservation"],
            "receipt": receipt, "handback": signed, "activity_ms": 40,
            "accepted_ms": None if completed else 46, "stop_ms": None if completed else 48,
            "exit_observed_ms": 81, "handback_checked_ms": 92, "returned_ms": 98}


class Evidence(unittest.TestCase):
    def test_read_both_outcomes_and_refuse_a_different_unit_or_timeline(self):
        with tempfile.TemporaryDirectory() as d:
            directory = Path(d).resolve()
            report = directory / "trial.json"
            saved = directory / f"exit-{UNIT}.json"

            def write(doc):
                for path, data in ((report, doc), (saved, doc["terminal"])):
                    path.write_text(json.dumps(data, sort_keys=path == report, separators=(",", ":")))
                    path.chmod(0o600)
                return hashlib.sha256(report.read_bytes()).hexdigest()

            for completed in (False, True):
                doc = record(completed)
                proof = write(doc)
                result = read_return(directory, proof, PIN, UNIT, completed)
                self.assertEqual((result.busy, result.exited, result.observed), (40, 68, 81))
                for args in ((proof, digest("other"), completed), (digest("other"), UNIT, completed),
                             (proof, UNIT, not completed)):
                    with self.assertRaises(ValueError):
                        read_return(directory, args[0], PIN, *args[1:])
                saved.unlink()
                with self.assertRaises(ValueError):
                    read_return(directory, proof, PIN, UNIT, completed)
                saved.write_text("{}")
                saved.chmod(0o600)
                with self.assertRaises(ValueError):
                    read_return(directory, proof, PIN, UNIT, completed)
                write(doc)
                saved.chmod(0o644)
                with self.assertRaises(ValueError):
                    read_return(directory, proof, PIN, UNIT, completed)

            for key, value in (("accepted_ms", None), ("stop_ms", 68), ("stop_ms", 45),
                               ("exit_observed_ms", 67), ("handback_checked_ms", 80),
                               ("returned_ms", 160), ("accepted_ms", 72),
                               ("reservation", digest("wrong")), ("terminal_sha256", digest("other"))):
                doc = record(False)
                doc[key] = value
                with self.assertRaises(ValueError):
                    read_return(directory, write(doc), PIN, UNIT, False)
            for key in ("image", "binding", "finished"):
                doc = record(False)
                doc["terminal"][key] += "x"
                with self.assertRaises(ValueError):
                    read_return(directory, write(doc), PIN, UNIT, False)


if __name__ == "__main__":
    unittest.main()
