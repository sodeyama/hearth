"""Single-pool test allocator for the operator of an isolated writer trial."""

from __future__ import annotations

import hashlib
import json
import os
import re
import sqlite3
from contextlib import contextmanager
from dataclasses import asdict, dataclass
from pathlib import Path


def digest(*fields):
    message = json.dumps(fields, separators=(",", ":"), sort_keys=True)
    return hashlib.sha256(message.encode("ascii")).hexdigest()


def fingerprint(value):
    return (type(value) is str and re.fullmatch("[a-f0-9]{64}", value)
            and value != "0" * 64)


def ordered(*times):
    return all(type(t) is int and 0 < t < 2**63 for t in times) and sorted(times) == list(times)


@dataclass(frozen=True)
class Parent:
    reference: str
    host: str
    pool: str
    begins_ms: int
    ends_ms: int

    def validate(self):
        if not (all(map(fingerprint, (self.reference, self.host, self.pool)))
                and ordered(self.begins_ms, self.ends_ms)
                and self.begins_ms < self.ends_ms):
            raise ValueError("invalid parent")


@dataclass(frozen=True)
class Grant:
    authority: str
    host: str
    pool: str
    account: str
    allocation: str
    generation: str
    begins_ms: int
    ends_ms: int
    gpu_count: int = 1

    def encode(self):
        return json.dumps(asdict(self), sort_keys=True)


@dataclass(frozen=True)
class Return:
    allocation: str
    unit: str
    busy: int
    exited: int
    handback: int
    returned: int
    completed: bool
    observed: int
    accepted: int | None = None
    stopped: int | None = None


class Slot:
    def __init__(self, directory, parent):
        parent.validate()
        root = Path(directory)
        if not root.is_dir() or root.is_symlink() or root.stat().st_mode & 0o077:
            raise ValueError("use a private operator directory")
        self.path = root.resolve() / "custody.sqlite"
        self.parent = parent

    @classmethod
    def provision(cls, directory, parent):
        slot = cls(directory, parent)
        os.close(os.open(slot.path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600))
        with slot._transaction() as db:
            db.execute("""CREATE TABLE slot(
                id INTEGER PRIMARY KEY CHECK(id=1), parent TEXT NOT NULL,
                epoch INTEGER NOT NULL, terms TEXT, unit TEXT, bound INTEGER,
                busy INTEGER, cancelled INTEGER, retired INTEGER NOT NULL)""")
            db.execute("INSERT INTO slot(id,parent,epoch,retired) VALUES(1,?,0,?)",
                       (digest(asdict(parent)), parent.begins_ms))
        return slot

    @contextmanager
    def _transaction(self):
        if self.path.is_symlink() or self.path.stat().st_mode & 0o077:
            raise ValueError("untrusted ledger")
        db = sqlite3.connect(self.path.as_uri() + "?mode=rw", uri=True, timeout=0.3)
        try:
            db.row_factory = sqlite3.Row
            with db:
                db.execute("BEGIN IMMEDIATE")
                yield db
        finally:
            db.close()

    def _row(self, db):
        row = db.execute("SELECT * FROM slot WHERE id=1").fetchone()
        if row is None or row["parent"] != digest(asdict(self.parent)):
            raise ValueError("missing slot or wrong parent")
        return row

    def _update(self, db, row, **changes):
        fields = ", ".join(f"{name}=?" for name in changes)
        result = db.execute(f"UPDATE slot SET {fields} WHERE id=1", tuple(changes.values()))
        if result.rowcount != 1 or dict(self._row(db)) != {**row, **changes}:
            raise ValueError("incomplete allocation change")

    def grant(self, account, now, end):
        p = self.parent
        if not (fingerprint(account) and ordered(p.begins_ms, now, end, p.ends_ms)
                and p.begins_ms < now < end < p.ends_ms):
            raise ValueError("grant must be interior to the parent")
        with self._transaction() as db:
            row = self._row(db)
            if row["terms"] is not None or now < row["retired"]:
                return None
            epoch = row["epoch"] + 1
            authority = digest("trial", row["parent"])
            generation = digest(authority, epoch, os.urandom(16).hex())
            grant = Grant(authority, p.host, p.pool, account,
                          digest(generation, account, now, end), generation, now, end)
            self._update(db, row, epoch=epoch, terms=grant.encode(), unit=None,
                         bound=None, busy=None, cancelled=None)
            return grant

    @staticmethod
    def _active(row, grant, now):
        return (row["terms"] == grant.encode() and row["cancelled"] is None
                and ordered(row["bound"] or grant.begins_ms, now) and now < grant.ends_ms)

    def active(self, grant, now):
        with self._transaction() as db:
            return self._active(self._row(db), grant, now)

    def observe(self, grant, now):
        with self._transaction() as db:
            row = self._row(db)
            if row["terms"] != grant.encode():
                return None
            actual = Grant(**json.loads(row["terms"]))
            if self._active(row, actual, now):
                return actual, True
            if (ordered(row["bound"], row["busy"], row["cancelled"], now)
                    and now < actual.ends_ms):
                return actual, False
            return None

    def bind(self, grant, unit, now):
        with self._transaction() as db:
            row = self._row(db)
            if not (fingerprint(unit) and row["unit"] is None and self._active(row, grant, now)):
                return False
            self._update(db, row, unit=unit, bound=now)
            return True

    def withdraw(self, grant, unit, busy, now):
        with self._transaction() as db:
            row = self._row(db)
            if not (self._active(row, grant, now) and row["unit"] == unit
                    and ordered(row["bound"], busy, now)):
                return False
            self._update(db, row, busy=busy, cancelled=now)
            return True

    def retire(self, grant, proof, confirm):
        with self._transaction() as db:
            row = self._row(db)
            if not (row["terms"] == grant.encode() and proof.allocation == grant.allocation
                    and proof.unit == row["unit"] and fingerprint(proof.unit)
                    and ordered(row["bound"], proof.busy, proof.exited, proof.observed, proof.handback,
                                proof.returned, self.parent.ends_ms)
                    and proof.busy < proof.exited and proof.returned < grant.ends_ms):
                return False
            cut = row["cancelled"]
            if cut is None:
                if proof.completed is not True or proof.accepted is not None or proof.stopped is not None:
                    return False
            elif not (proof.completed is False and proof.busy == row["busy"]
                      and ordered(proof.busy, cut, proof.accepted, proof.stopped, proof.exited)
                      and proof.stopped < proof.exited):
                return False
            now = confirm(self.parent, grant, proof)
            if not ordered(proof.returned, now) or now >= self.parent.ends_ms:
                return False
            self._update(db, row, terms=None, retired=now)
            return True
