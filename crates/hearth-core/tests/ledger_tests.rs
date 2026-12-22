//! Adversarial tests for the mutual credit ledger and Openness Escrow.

use chrono::{DateTime, TimeZone, Utc};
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
