//! Adversarial tests for the mutual credit ledger and Openness Escrow.

use chrono::{DateTime, Duration, TimeZone, Utc};
use hearth_core::{
    Account, EscrowStatus, EscrowTerms, LedgerError, LedgerPolicy, MutualCreditLedger,
};

const ALICE: &str = "github:alice@guild.a";

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap()
}

fn terms(collateral_ncu: f64) -> EscrowTerms<'static> {
    EscrowTerms {
        job_id: "job-1",
        requester_id: ALICE,
        collateral_ncu,
        publish_target_uri: "hf://alice/open",
        license: "MIT",
        publication_window_hours: 24,
    }
}

#[test]
fn rejects_non_finite_and_non_positive_amounts() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -1.0] {
        let mut ledger = MutualCreditLedger::default();
        assert!(matches!(
            ledger.credit_verified_work(ALICE, bad, t0()),
            Err(LedgerError::InvalidParameter(_))
        ));
        assert!(matches!(
            ledger.charge_compute(ALICE, bad, t0()),
            Err(LedgerError::InvalidParameter(_))
        ));
        assert_eq!(ledger.balance_of(ALICE, t0()), 0.0);

        // The overdraft floor must still hold after the rejected calls.
        assert!(matches!(
            ledger.charge_compute(ALICE, 1e9, t0()),
            Err(LedgerError::OverdraftExceeded { .. })
        ));
    }
}

#[test]
fn finite_payments_cannot_give_a_member_an_infinite_balance() {
    let mut ledger = MutualCreditLedger::default();
    ledger.credit_verified_work(ALICE, f64::MAX, t0()).unwrap();
    let after = t0() + Duration::days(1);
    assert!(ledger.credit_verified_work(ALICE, f64::MAX, after).is_err());
    assert_eq!(ledger.balance_of(ALICE, t0()), f64::MAX);
}

#[test]
fn rejects_non_finite_ledger_parameters() {
    assert!(LedgerPolicy::new(f64::NAN, -25.0).is_err());
    assert!(LedgerPolicy::new(f64::INFINITY, -25.0).is_err());
    assert!(LedgerPolicy::new(30.0, f64::NAN).is_err());
    assert!(LedgerPolicy::new(30.0, f64::NEG_INFINITY).is_err());
}

/// Lock `collateral` for a week, publish, and return the resulting balance.
fn balance_after_week_long_escrow(starting_credit: f64, collateral: f64) -> f64 {
    let mut ledger = MutualCreditLedger::new(LedgerPolicy::new(7.0, -25.0).unwrap());
    if starting_credit > 0.0 {
        ledger
            .credit_verified_work(ALICE, starting_credit, t0())
            .unwrap();
    }
    ledger
        .lock_openness_escrow(terms(collateral), t0())
        .unwrap();
    let published_at = t0() + Duration::days(7);
    ledger
        .settle_openness_escrow("job-1", "sha256:abc", published_at)
        .unwrap();
    ledger.balance_of(ALICE, published_at)
}

#[test]
fn escrow_does_not_shelter_credit_from_decay() {
    // One half-life passes: 100 NCU must become 50 whether or not it was locked.
    assert!((balance_after_week_long_escrow(100.0, 100.0) - 50.0).abs() < 1e-9);
    assert!((balance_after_week_long_escrow(100.0, 40.0) - 50.0).abs() < 1e-9);
}

#[test]
fn borrowed_collateral_is_refunded_in_full() {
    // Debt does not decay, so publishing on time must not leave any behind.
    assert!(balance_after_week_long_escrow(0.0, 10.0).abs() < 1e-9);
    // Mixed funding: only the 4 NCU that were owned decay.
    assert!((balance_after_week_long_escrow(4.0, 10.0) - 2.0).abs() < 1e-9);
}

#[test]
fn reserved_quotes_count_against_the_overdraft_limit() {
    let policy = LedgerPolicy::new(30.0, -10.0).unwrap();
    let account = Account::open(t0());
    assert!(policy.check_funds(&account, 6.0, 4.0, t0()).is_ok());
    assert!(matches!(
        policy.check_funds(&account, 6.0, 4.1, t0()),
        Err(LedgerError::OverdraftExceeded { .. })
    ));
}

#[test]
fn a_reserved_quote_is_paid_even_after_the_balance_decays() {
    let policy = LedgerPolicy::new(1.0, 0.0).unwrap();
    let mut account = Account::open(t0());
    policy.credit(&mut account, 10.0, t0()).unwrap();
    policy.check_funds(&account, 0.0, 10.0, t0()).unwrap();

    let later = t0() + Duration::days(1);
    assert!(policy.charge(&mut account, 0.0, 10.0, later).is_err());
    policy.charge_reserved(&mut account, 10.0, later).unwrap();
    assert!((policy.balance(&account, later) + 5.0).abs() < 1e-9);
}

#[test]
fn the_publication_clock_starts_when_the_job_closes() {
    let policy = LedgerPolicy::default();
    let mut account = Account::open(t0());
    let mut escrow = policy
        .lock_escrow(&mut account, 0.0, terms(10.0), t0())
        .unwrap();

    // A job that waits a month for workers cannot be forfeited.
    let closed_at = t0() + Duration::days(30);
    assert!(matches!(
        policy.forfeit_escrow(&mut account, &mut escrow, closed_at),
        Err(LedgerError::EscrowNotExpired(_))
    ));

    escrow.start_publication_window(closed_at);
    let deadline = closed_at + Duration::hours(24);
    let late = deadline + Duration::seconds(1);
    assert!(matches!(
        policy.settle_escrow(&mut account, &mut escrow, "sha256:a", late, late),
        Err(LedgerError::PublicationTooLate(_))
    ));
    assert_eq!(escrow.status, EscrowStatus::Locked);

    // Published in time, confirmed later.
    policy
        .settle_escrow(&mut account, &mut escrow, "sha256:a", deadline, late)
        .unwrap();
    assert_eq!(escrow.status, EscrowStatus::Settled);
    assert!(policy.balance(&account, late).abs() < 1e-9);
}

#[test]
fn an_escrow_is_finalized_only_once() {
    let policy = LedgerPolicy::default();
    let mut account = Account::open(t0());
    let mut escrow = policy
        .lock_escrow(&mut account, 0.0, terms(10.0), t0())
        .unwrap();
    policy
        .release_escrow(&mut account, &mut escrow, t0())
        .unwrap();
    assert_eq!(escrow.status, EscrowStatus::Released);
    assert!(matches!(
        policy.release_escrow(&mut account, &mut escrow, t0()),
        Err(LedgerError::EscrowAlreadyFinalized(_))
    ));
    assert_eq!(policy.balance(&account, t0()), 0.0);
}

#[test]
fn frequent_updates_do_not_postpone_decay() {
    let policy = LedgerPolicy::new(1.0 / 86_400.0, 0.0).unwrap(); // one-second half-life
    let mut account = Account::open(t0());
    policy.credit(&mut account, 100.0, t0()).unwrap();
    for tick in 1..=4 {
        let now = t0() + Duration::milliseconds(500 * tick);
        policy.credit(&mut account, 1e-9, now).unwrap();
    }
    let balance = policy.balance(&account, t0() + Duration::seconds(2));
    assert!((balance - 25.0).abs() < 1e-6, "{balance}");
}
