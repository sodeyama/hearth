//! Adversarial tests for the mutual credit ledger and Openness Escrow.

use chrono::{DateTime, Duration, TimeZone, Utc};
use hearth_core::{LedgerError, MutualCreditLedger};

const ALICE: &str = "github:alice@guild.a";

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap()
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
fn rejects_non_finite_ledger_parameters() {
    assert!(MutualCreditLedger::new(f64::NAN, -25.0).is_err());
    assert!(MutualCreditLedger::new(f64::INFINITY, -25.0).is_err());
    assert!(MutualCreditLedger::new(30.0, f64::NAN).is_err());
    assert!(MutualCreditLedger::new(30.0, f64::NEG_INFINITY).is_err());
}

/// Lock `collateral` for a week, publish, and return the resulting balance.
fn balance_after_week_long_escrow(starting_credit: f64, collateral: f64) -> f64 {
    let mut ledger = MutualCreditLedger::new(7.0, -25.0).unwrap();
    if starting_credit > 0.0 {
        ledger
            .credit_verified_work(ALICE, starting_credit, t0())
            .unwrap();
    }
    ledger
        .lock_openness_escrow(
            "job-1",
            ALICE,
            collateral,
            "hf://alice/open",
            "MIT",
            168,
            t0(),
        )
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
