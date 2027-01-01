"""Run with python3 -B scripts/trial_slot_test.py, without a GPU."""

import multiprocessing
import sqlite3
import tempfile
import unittest
from concurrent.futures import ProcessPoolExecutor
from contextlib import closing
from dataclasses import replace

from trial_slot import Parent, Return, Slot, digest


ROOT = Parent(digest("booking"), digest("host"), digest("pool"), 10, 1000)
ONE, TWO, UNIT = map(digest, ("one", "two", "unit"))


def acquire(directory, account):
    return Slot(directory, ROOT).grant(account, 20, 90)


def lose_confirmation(directory, ticket, proof, fail_before_commit):
    def confirm(*_):
        if fail_before_commit:
            raise TimeoutError
        return 40

    slot = Slot(directory, ROOT)
    if slot.retire(ticket, proof, confirm):
        raise TimeoutError


def query_return(directory, ticket, proof):
    return Slot(directory, ROOT).confirmed_at(ticket, proof)


def offer_next(directory):
    return Slot(directory, ROOT).grant(TWO, 50, 120)


class SlotTest(unittest.TestCase):
    def setUp(self):
        path = tempfile.TemporaryDirectory()
        self.addCleanup(path.cleanup)
        self.root = path.name
        self.slot = Slot.provision(self.root, ROOT)

    def test_a_reopen_cannot_reset_or_move_a_slot(self):
        with self.assertRaises(FileExistsError):
            Slot.provision(self.root, ROOT)
        for field in ("reference", "host", "pool"):
            different = Slot(self.root, replace(ROOT, **{field: digest("other")}))
            with self.assertRaises(ValueError):
                different.grant(ONE, 20, 200)
        with tempfile.TemporaryDirectory() as other:
            with self.assertRaises(FileNotFoundError):
                Slot(other, ROOT).grant(ONE, 20, 200)

    def test_processes_contend_for_one_grant_and_expiry_never_frees_it(self):
        with ProcessPoolExecutor(2, mp_context=multiprocessing.get_context("spawn")) as pool:
            calls = [pool.submit(acquire, self.root, tenant) for tenant in (ONE, TWO)]
            winners = [g for c in calls if (g := c.result(timeout=10))]
        self.assertEqual(len(winners), 1)
        ticket = winners[0]
        self.assertTrue(self.slot.active(ticket, 89))
        self.assertEqual(self.slot.observe(ticket, 89), (ticket, True))
        self.assertFalse(self.slot.active(ticket, 90))
        self.assertIsNone(self.slot.observe(ticket, 90))
        self.assertIsNone(Slot(self.root, ROOT).grant(ONE, 100, 200))

    def test_require_exact_terms_and_confirmed_exit_before_reusing_a_revoked_slot(self):
        for start, end in ((10, 30), (20, 20), (20, 1000)):
            with self.assertRaises(ValueError):
                self.slot.grant(ONE, start, end)
        ticket = self.slot.grant(ONE, 20, 90)
        other = replace(ticket, account=TWO)
        self.assertFalse(self.slot.active(other, 21))
        self.assertFalse(self.slot.bind(other, UNIT, 21))
        self.assertTrue(self.slot.bind(ticket, UNIT, 22))
        self.assertFalse(self.slot.bind(ticket, digest("second"), 23))
        self.assertFalse(self.slot.withdraw(ticket, UNIT, 21, 24))
        self.assertFalse(self.slot.withdraw(other, UNIT, 23, 24))
        self.assertTrue(self.slot.withdraw(ticket, UNIT, 24, 25))
        after = Slot(self.root, ROOT)
        self.assertFalse(after.active(ticket, 26))
        self.assertEqual(after.observe(ticket, 26), (ticket, False))
        self.assertIsNone(after.observe(other, 26))
        self.assertIsNone(after.observe(ticket, 24))
        self.assertIsNone(after.grant(TWO, 27, 100))
        result = Return(ticket.allocation, UNIT, 24, 30, 31, 32, False, 31, 26, 27)
        for wrong in [replace(result, unit=ONE), replace(result, busy=23),
                      replace(result, accepted=None), replace(result, stopped=None),
                      replace(result, accepted=24), replace(result, accepted=28),
                      replace(result, observed=29), replace(result, observed=32),
                      replace(result, stopped=30), replace(result, stopped=True),
                      replace(result, exited=27), replace(result, stopped=31, accepted=30),
                      replace(result, allocation=ONE), replace(result, completed=True),
                      replace(result, exited=25), replace(result, returned=90),
                      replace(result, handback=29)]:
            self.assertFalse(after.retire(ticket, wrong, lambda *_: self.fail()))
        for at in (None, True, 31, 1000):
            self.assertFalse(after.retire(ticket, result, lambda *_: at))
        with self.assertRaises(TimeoutError):
            after.retire(ticket, result, self.unreachable)
        self.assertIsNone(self.slot.grant(TWO, 50, 110))
        self.assertTrue(after.retire(ticket, result, lambda *_: 55))
        self.assertIsNone(after.grant(TWO, 54, 115))
        fresh = self.slot.grant(TWO, 56, 115)
        self.assertNotEqual(ticket.generation, fresh.generation)
        self.assertIsNone(after.observe(ticket, 61))
        self.assertFalse(after.withdraw(ticket, UNIT, 60, 61))
        self.assertFalse(after.retire(ticket, result, lambda *_: self.fail()))
        self.assertTrue(after.active(fresh, 61))
        self.assertTrue(after.bind(fresh, ONE, 62))
        finish = Return(fresh.allocation, ONE, 65, 70, 71, 72, True, 71)
        self.assertFalse(self.slot.retire(fresh, replace(finish, accepted=66), lambda *_: self.fail()))
        self.assertFalse(self.slot.retire(fresh, replace(finish, stopped=67), lambda *_: self.fail()))
        self.assertTrue(after.retire(fresh, finish, lambda *_: 80))

    def test_every_ignored_transition_leaves_the_previous_occupant_unchanged(self):
        def ignored(change):
            with closing(sqlite3.connect(self.slot.path)) as db, db:
                db.execute("""CREATE TRIGGER skip BEFORE UPDATE ON slot
                              BEGIN SELECT RAISE(IGNORE); END""")
            with self.assertRaises(ValueError):
                change()
            with closing(sqlite3.connect(self.slot.path)) as db, db:
                db.execute("DROP TRIGGER skip")

        ignored(lambda: self.slot.grant(ONE, 20, 90))
        ticket = self.slot.grant(ONE, 20, 90)
        self.assertTrue(self.slot.active(ticket, 21))
        ignored(lambda: self.slot.bind(ticket, UNIT, 22))
        self.assertTrue(self.slot.bind(ticket, UNIT, 22))
        ignored(lambda: self.slot.withdraw(ticket, UNIT, 24, 25))
        self.assertEqual(self.slot.observe(ticket, 26), (ticket, True))
        self.assertTrue(self.slot.withdraw(ticket, UNIT, 27, 28))
        proof = Return(ticket.allocation, UNIT, 27, 35, 38, 40, False, 36, 29, 30)
        ignored(lambda: self.slot.retire(ticket, proof, lambda *_: 42))
        other = Slot(self.root, ROOT)
        self.assertIsNone(other.grant(TWO, 43, 95))
        self.assertEqual(other.observe(ticket, 44), (ticket, False))
        self.assertTrue(other.retire(ticket, proof, lambda *_: 45))
        self.assertIsNotNone(other.grant(TWO, 46, 99))

    def test_a_changed_confirmation_time_cannot_commit(self):
        ticket = self.slot.grant(ONE, 20, 90)
        self.assertTrue(self.slot.bind(ticket, UNIT, 22))
        proof = Return(ticket.allocation, UNIT, 25, 30, 32, 34, True, 31)
        with closing(sqlite3.connect(self.slot.path)) as db, db:
            db.execute("""CREATE TRIGGER shift AFTER UPDATE OF retired ON slot
                          BEGIN UPDATE slot SET retired=35 WHERE id=1; END""")
        with self.assertRaises(ValueError):
            self.slot.retire(ticket, proof, lambda *_: 39)
        other = Slot(self.root, ROOT)
        self.assertTrue(other.active(ticket, 41))
        self.assertIsNone(other.grant(TWO, 43, 90))
        with closing(sqlite3.connect(self.slot.path)) as db, db:
            db.execute("DROP TRIGGER shift")
        self.assertTrue(other.retire(ticket, proof, lambda *_: 44))

    def test_confirmations_reconcile_only_the_same_return_even_after_reuse(self):
        ticket = self.slot.grant(ONE, 20, 90)
        self.assertTrue(self.slot.bind(ticket, UNIT, 22))
        self.assertTrue(self.slot.withdraw(ticket, UNIT, 25, 26))
        proof = Return(ticket.allocation, UNIT, 25, 30, 32, 34, False, 31, 27, 28)
        after = Slot(self.root, ROOT)
        self.assertIsNone(after.confirmed_at(ticket, proof))
        with self.assertRaises(TimeoutError):
            self.slot.retire(ticket, proof, self.unreachable)
        self.assertIsNone(after.confirmed_at(ticket, proof))
        self.assertIsNone(after.grant(TWO, 35, 99))
        self.slot.retire(ticket, proof, lambda *_: 40)
        self.assertEqual(after.confirmed_at(ticket, proof), 40)
        self.assertFalse(self.slot.retire(ticket, proof, self.unreachable))
        fresh = after.grant(TWO, 50, 120)
        self.assertTrue(after.bind(fresh, ONE, 51))
        before = self.slot.path.read_bytes()
        self.assertEqual(self.slot.confirmed_at(ticket, proof), 40)
        for field in ("authority", "host", "account", "pool", "allocation", "generation"):
            other = replace(ticket, **{field: digest("different", field)})
            self.assertNotEqual(ticket, other)
            self.assertIsNone(after.confirmed_at(other, proof))
        for change in (dict(begins_ms=21), dict(ends_ms=91), dict(gpu_count=True)):
            self.assertIsNone(after.confirmed_at(replace(ticket, **change), proof))
        for change in (dict(allocation=fresh.allocation), dict(unit=ONE), dict(busy=24),
                       dict(exited=29), dict(handback=33), dict(returned=35),
                       dict(completed=0), dict(observed=30), dict(accepted=None), dict(stopped=27)):
            self.assertIsNone(after.confirmed_at(ticket, replace(proof, **change)))
        self.assertEqual(self.slot.path.read_bytes(), before)
        self.assertTrue(after.active(fresh, 53))
        finish = Return(fresh.allocation, ONE, 55, 60, 62, 64, True, 61)
        self.assertTrue(after.retire(fresh, finish, lambda *_: 70))
        final = Slot(self.root, ROOT)
        self.assertIsNone(final.confirmed_at(ticket, finish))
        self.assertEqual(final.confirmed_at(ticket, proof), 40)
        self.assertEqual(final.confirmed_at(fresh, finish), 70)

    def test_retirement_and_its_confirmation_commit_together(self):
        ticket = self.slot.grant(ONE, 20, 90)
        self.assertTrue(self.slot.bind(ticket, UNIT, 22))
        proof = Return(ticket.allocation, UNIT, 25, 30, 32, 34, True, 31)
        for trigger in (
                "BEFORE INSERT ON confirmations BEGIN SELECT RAISE(IGNORE); END",
                "AFTER INSERT ON confirmations BEGIN UPDATE confirmations SET stamp=36; END",
                "BEFORE UPDATE OF retired ON slot BEGIN SELECT RAISE(IGNORE); END"):
            with closing(sqlite3.connect(self.slot.path)) as db, db:
                db.execute("CREATE TRIGGER partial " + trigger)
            with self.assertRaises(ValueError):
                self.slot.retire(ticket, proof, lambda *_: 40)
            reopened = Slot(self.root, ROOT)
            self.assertIsNone(reopened.confirmed_at(ticket, proof))
            self.assertIsNone(reopened.grant(TWO, 41, 95))
            with closing(sqlite3.connect(self.slot.path)) as db, db:
                db.execute("DROP TRIGGER partial")
        self.assertTrue(self.slot.retire(ticket, proof, lambda *_: 50))
        with closing(sqlite3.connect(self.slot.path)) as db, db:
            db.execute("DELETE FROM confirmations")
        with self.assertRaises(ValueError):
            self.slot.grant(TWO, 51, 110)
        with self.assertRaises(ValueError):
            self.slot.confirmed_at(ticket, proof)

    def test_legacy_slots_do_not_gain_an_invented_confirmation(self):
        from dataclasses import asdict

        with closing(sqlite3.connect(self.slot.path)) as db, db:
            legacy = digest(asdict(ROOT))
            self.assertNotEqual(db.execute("SELECT parent FROM slot").fetchone()[0], legacy)
        with tempfile.TemporaryDirectory() as root:
            old = Slot(root, ROOT)
            old.path.touch(mode=0o600)
            with closing(sqlite3.connect(old.path)) as db, db:
                db.execute("""CREATE TABLE slot(id INTEGER PRIMARY KEY, parent TEXT,
                    epoch INTEGER, terms TEXT, unit TEXT, bound INTEGER,
                    busy INTEGER, cancelled INTEGER, retired INTEGER)""")
                db.execute("INSERT INTO slot(id, parent, epoch, retired) VALUES(1,?,0,10)",
                           (legacy,))
            ticket = old.grant(ONE, 20, 90)
            self.assertTrue(old.bind(ticket, UNIT, 22))
            proof = Return(ticket.allocation, UNIT, 25, 30, 32, 34, True, 31)
            self.assertTrue(old.retire(ticket, proof, lambda *_: 40))
            self.assertIsNone(Slot(root, ROOT).confirmed_at(ticket, proof))
            with closing(sqlite3.connect(old.path)) as db, db:
                self.assertEqual(db.execute("SELECT name FROM sqlite_master "
                                            "WHERE type='table'").fetchall(), [("slot",)])

    def test_partial_activity_never_revives_a_withdrawn_unit(self):
        for column, value in (
                ("busy", None), ("cancelled", None), ("bound", None), ("unit", None),
                ("busy", 21), ("cancelled", 24), ("bound", 19), ("bound", 27),
                ("cancelled", 90), ("unit", "invalid"), ("epoch", 0), ("terms", "{}")):
            with self.subTest(column=column, value=value), tempfile.TemporaryDirectory() as root:
                slot = Slot.provision(root, ROOT)
                ticket = slot.grant(ONE, 20, 90)
                self.assertTrue(slot.bind(ticket, UNIT, 22))
                self.assertTrue(slot.withdraw(ticket, UNIT, 25, 26))
                normal = Return(ticket.allocation, UNIT, 25, 30, 32, 34, True, 31)
                stopped = replace(normal, completed=False, accepted=27, stopped=28)
                with closing(sqlite3.connect(slot.path)) as db, db:
                    original, = db.execute(f"SELECT {column} FROM slot").fetchone()
                    db.execute(f"UPDATE slot SET {column}=?", (value,))
                other = Slot(root, ROOT)
                with self.assertRaises(ValueError):
                    other.active(ticket, 35)
                with self.assertRaises(ValueError):
                    other.observe(ticket, 35)
                with self.assertRaises(ValueError):
                    other.retire(ticket, normal, self.unreachable)
                with self.assertRaises(ValueError):
                    other.retire(ticket, stopped, self.unreachable)
                with self.assertRaises(ValueError):
                    other.grant(TWO, 36, 99)
                with closing(sqlite3.connect(slot.path)) as db, db:
                    self.assertEqual(db.execute("SELECT COUNT(*) FROM confirmations").fetchone(), (0,))
                    db.execute(f"UPDATE slot SET {column}=?", (original,))
                self.assertEqual(other.observe(ticket, 36), (ticket, False))
                self.assertFalse(slot.retire(ticket, normal, self.unreachable))
                self.assertTrue(slot.retire(ticket, stopped, lambda *_: 39))
                self.assertEqual(slot.confirmed_at(ticket, stopped), 39)
                self.assertIsNotNone(slot.grant(TWO, 40, 99))

    def test_response_loss_in_another_process_does_not_imply_a_free_slot(self):
        for before in (True, False):
            with self.subTest(before=before), tempfile.TemporaryDirectory() as root:
                book = Slot.provision(root, ROOT)
                ticket = book.grant(ONE, 20, 90)
                self.assertTrue(book.bind(ticket, UNIT, 22))
                self.assertTrue(book.withdraw(ticket, UNIT, 23, 24))
                proof = Return(ticket.allocation, UNIT, 23, 30, 32, 34, False, 31, 25, 26)
                with ProcessPoolExecutor(1, mp_context=multiprocessing.get_context("spawn")) as p:
                    attempt = p.submit(lose_confirmation, root, ticket, proof, before)
                    with self.assertRaises(TimeoutError):
                        attempt.result(timeout=10)
                    self.assertTrue(attempt.done())
                expected = None if before else 40
                self.assertEqual(book.confirmed_at(ticket, proof), expected)
                with ProcessPoolExecutor(2, mp_context=multiprocessing.get_context("spawn")) as p:
                    history = p.submit(query_return, root, ticket, proof)
                    competing = p.submit(offer_next, root)
                    self.assertEqual(history.result(timeout=10), expected)
                    successor = competing.result(timeout=10)
                reopened = Slot(root, ROOT)
                self.assertEqual(reopened.confirmed_at(ticket, proof), expected)
                if before:
                    self.assertIsNone(successor)
                    self.assertEqual(reopened.observe(ticket, 51), (ticket, False))
                    self.assertIsNone(reopened.observe(ticket, ticket.ends_ms))
                    self.assertIsNone(reopened.grant(TWO, ticket.ends_ms, 130))
                else:
                    self.assertIsNotNone(successor)
                    self.assertFalse(reopened.retire(ticket, proof, self.unreachable))
                    self.assertTrue(reopened.active(successor, 51))
                    self.assertIsNone(reopened.confirmed_at(successor, proof))

    @staticmethod
    def unreachable(*_):
        raise TimeoutError


if __name__ == "__main__":
    unittest.main()
