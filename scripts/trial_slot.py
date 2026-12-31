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
        self.journal = digest("hearth/trial/confirmations/v1", asdict(parent))

    @classmethod
    def provision(cls, directory, parent):
        slot = cls(directory, parent)
        os.close(os.open(slot.path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600))
        with slot._transaction() as db:
            db.execute("""CREATE TABLE slot(
                id INTEGER PRIMARY KEY CHECK(id=1), parent TEXT NOT NULL,
                epoch INTEGER NOT NULL, terms TEXT, unit TEXT, bound INTEGER,
                busy INTEGER, cancelled INTEGER, retired INTEGER NOT NULL, latest TEXT)""")
            db.execute("""CREATE TABLE confirmations(
                epoch INTEGER PRIMARY KEY CHECK(epoch>0), allocation TEXT UNIQUE NOT NULL,
                decision TEXT NOT NULL, stamp INTEGER NOT NULL, receipt TEXT NOT NULL)""")
            db.execute("INSERT INTO slot(id,parent,epoch,retired) VALUES(1,?,0,?)",
                       (slot.journal, parent.begins_ms))
        return slot

    @contextmanager
    def _transaction(self, read_only=False):
        if self.path.is_symlink() or self.path.stat().st_mode & 0o077:
            raise ValueError("untrusted ledger")
        mode = "ro" if read_only else "rw"
        db = sqlite3.connect(f"{self.path.as_uri()}?mode={mode}", uri=True, timeout=0.3)
        try:
            db.row_factory = sqlite3.Row
            with db:
                db.execute("BEGIN" if read_only else "BEGIN IMMEDIATE")
                yield db
        finally:
            db.close()

    def _check_occupancy(self, row):
        epoch, last = row["epoch"], row["retired"]
        unit, bound = row["unit"], row["bound"]
        busy, cut = row["busy"], row["cancelled"]
        p = self.parent
        if not (type(epoch) is int and epoch >= 0 and ordered(p.begins_ms, last)
                and last < p.ends_ms):
            raise ValueError("invalid ledger position")
        if row["terms"] is None:
            begin, end = p.begins_ms, last
            if (epoch == 0) != (unit is None):
                raise ValueError("incomplete retirement")
        else:
            try:
                grant = Grant(**json.loads(row["terms"]))
            except TypeError as exc:
                raise ValueError("invalid terms") from exc
            begin, end = grant.begins_ms, grant.ends_ms
            if not (epoch > 0 and grant.encode() == row["terms"]
                    and grant.authority == digest("trial", row["parent"])
                    and grant.host == p.host and grant.pool == p.pool
                    and type(grant.gpu_count) is int and grant.gpu_count == 1
                    and fingerprint(grant.account) and fingerprint(grant.generation)
                    and ordered(last, begin, end) and p.begins_ms < begin < end < p.ends_ms
                    and grant.allocation == digest(grant.generation, grant.account, begin, end)):
                raise ValueError("inconsistent terms")
        if unit is None:
            if any(value is not None for value in (bound, busy, cut)):
                raise ValueError("activity without a unit")
            return
        if not (fingerprint(unit) and ordered(begin, bound) and bound < end):
            raise ValueError("inconsistent unit binding")
        if (busy, cut) != (None, None) and not (ordered(bound, busy, cut) and cut < end):
            raise ValueError("inconsistent withdrawal")

    def _row(self, db):
        row = db.execute("SELECT * FROM slot WHERE id=1").fetchone()
        if row is None:
            raise ValueError("missing slot")
        self._check_occupancy(row)
        if "latest" not in row.keys():
            if row["parent"] != digest(asdict(self.parent)):
                raise ValueError("wrong parent")
            return row
        if row["parent"] != self.journal:
            raise ValueError("wrong parent")
        done = row["epoch"] - int(row["terms"] is not None)
        count, last = db.execute(
            "SELECT COUNT(*), COALESCE(MAX(epoch),0) FROM confirmations").fetchone()
        if done != count or done != last:
            raise ValueError("missing retirement")
        if done == 0:
            if row["latest"] is not None or row["retired"] != self.parent.begins_ms:
                raise ValueError("unexpected retirement")
        else:
            prior = db.execute("SELECT * FROM confirmations WHERE epoch=?", (last,)).fetchone()
            self._verify(prior)
            if row["latest"] != prior["receipt"] or row["retired"] != prior["stamp"]:
                raise ValueError("inconsistent retirement")
        return row

    def _verify(self, entry):
        if not (entry is not None and fingerprint(entry["allocation"])
                and fingerprint(entry["decision"])
                and ordered(self.parent.begins_ms, entry["stamp"], self.parent.ends_ms)
                and self.parent.begins_ms < entry["stamp"] < self.parent.ends_ms
                and entry["receipt"] == digest(self.journal, entry["epoch"], entry["allocation"],
                                               entry["decision"], entry["stamp"])):
            raise ValueError("inconsistent confirmation")

    def confirmed_at(self, grant, proof):
        with self._transaction(read_only=True) as db:
            if "latest" not in self._row(db).keys():
                return None
            record = db.execute("SELECT * FROM confirmations WHERE allocation=?",
                                (grant.allocation,)).fetchone()
            if record is None:
                return None
            self._verify(record)
            if record["decision"] != digest(asdict(grant), asdict(proof)):
                return None
            return record["stamp"]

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
            if "latest" not in row.keys():
                self._update(db, row, terms=None, retired=now)
                return True
            decision = digest(asdict(grant), asdict(proof))
            receipt = digest(self.journal, row["epoch"], grant.allocation, decision, now)
            result = db.execute("""INSERT INTO confirmations
                (epoch,allocation,decision,stamp,receipt) VALUES(?,?,?,?,?)""",
                                (row["epoch"], grant.allocation, decision, now, receipt))
            if result.rowcount != 1:
                raise ValueError("missing confirmation")
            self._update(db, row, terms=None, retired=now, latest=receipt)
            return True
