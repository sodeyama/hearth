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

    @staticmethod
    def unreachable(*_):
        raise TimeoutError


if __name__ == "__main__":
    unittest.main()
