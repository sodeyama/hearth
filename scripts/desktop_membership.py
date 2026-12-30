import json
from pathlib import Path
import sqlite3
import subprocess
import sys

from introductions import BINARY, DAEMON, call, serving, setup


def exercise(root, desktop):
    config, broker, port = setup(root, "home.example")
    with serving(config, port):
        pass

    def member(action, *args):
        return json.loads(call(DAEMON, "member", action, "--config", config, *args))

    def counts():
        path = root / "home.example" / "guild.db"
        with sqlite3.connect(f"file:{path}?mode=ro", uri=True) as db:
            return tuple(db.execute(f"SELECT COUNT(*) FROM {name}").fetchone()[0]
                         for name in ("members", "member_decisions", "owner_devices", "leases"))

    assert counts() == (0, 0, 0, 0)
    audience = member("audience")
    assert audience["broker_key"] == broker and audience["partners"] == []
    for index, outcome in enumerate(("approve", "decline"), start=1):
        directory = root / outcome
        directory.mkdir(mode=0o700)
        handle = f"github:reader{index}"
        key = directory / "identity.key"
        public = call(BINARY, "keygen", "--handle", handle, "--guild", "home.example", "--out", key)
        (directory / "operator.pub").write_text(broker)
        subprocess.run([desktop, BINARY, directory, "membership", "apply"], check=True, timeout=30)
        assert counts() == (index - 1, index - 1, 0, 0)
        file = directory / "hearth-application.json"
        assert file.stat().st_mode & 0o077 == 0
        assert "secret_key" not in file.read_text()
        assert json.loads(file.read_text())["body"]["member_key"] == public
        ref = (directory / "reference").read_text()
        review = member("review", "--application", file)
        assert review["reference"] == ref and review["audience_matches"] and review["in_window"]
        choice = ["--verified-handle", handle] if outcome == "approve" else ["--decline"]
        for name in ("decision.json", "recovered.json"):
            call(DAEMON, "member", "decide", "--config", config, "--application", file,
                 "--confirm", ref, *choice, "--out", directory / name)
        assert (directory / "decision.json").read_bytes() == (directory / "recovered.json").read_bytes()
        if outcome == "decline":
            other = root / "approve" / "decision.json"
            (directory / "other-decision.json").write_bytes(other.read_bytes())
        subprocess.run([desktop, BINARY, directory, "membership", outcome], check=True, timeout=30)
        assert counts() == (1, index, 0, 0)
    print("Desktop checked approval, refusal and replay, rejected another member's reply and started no work")


if __name__ == "__main__":
    exercise(Path(sys.argv[1]), Path(sys.argv[2]))
