use super::{SCORES_PER_AUDIT, most_to_score, scoring_price};

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct LikelihoodEstimate {
    pub shards: u32,
    pub writing_ncu: f64,
    pub audit_ncu: f64,
    pub estimated_ncu: f64,
}

impl LikelihoodEstimate {
    pub fn all_shards(items: u32, size: u32, rollouts: u32, price: f64) -> Option<Self> {
        if items == 0 || size == 0 || rollouts == 0 || !price.is_finite() || price <= 0.0 {
            return None;
        }
        let full = items.min(size).checked_mul(rollouts)?;
        let shards = items.div_ceil(size);
        let last = (items - (shards - 1) * size).checked_mul(rollouts)?;
        let audit = |n| SCORES_PER_AUDIT * scoring_price(price, full, most_to_score(n));
        let audit_ncu = f64::from(shards - 1) * audit(full) + audit(last);
        let writing_ncu = f64::from(shards) * price;
        let estimated_ncu = writing_ncu + audit_ncu;
        (estimated_ncu.is_finite() && audit_ncu > 0.0).then_some(Self {
            shards,
            writing_ncu,
            audit_ncu,
            estimated_ncu,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_score_is_quoted_at_the_full_shards_per_completion_rate() {
        let small = LikelihoodEstimate::all_shards(16, 4, 1, 1.25).unwrap();
        assert_eq!(
            small,
            LikelihoodEstimate {
                shards: 4,
                writing_ncu: 5.0,
                audit_ncu: 10.0,
                estimated_ncu: 15.0
            }
        );
        let over = LikelihoodEstimate::all_shards(1025, 1024, 1, 2.0).unwrap();
        assert_eq!(over.shards, 2);
        assert_eq!(over.audit_ncu, 1.5 + 12.0 / 1024.0);
        assert_eq!(over.estimated_ncu, over.audit_ncu + 4.0);
        let batch = LikelihoodEstimate::all_shards(1, u32::MAX, 512, 2.0).unwrap();
        assert_eq!(batch.audit_ncu, 3.0);
    }

    #[test]
    fn a_quote_never_wraps_or_overflows_and_does_not_walk_the_shards() {
        let price = LikelihoodEstimate::all_shards;
        assert_eq!(price(u32::MAX, 1, 1, 1.0).unwrap().shards, u32::MAX);
        assert!(price(u32::MAX, u32::MAX, 2, 1.0).is_none());
        for bad in [f64::MAX, f64::INFINITY, f64::NAN, -1.0, 0.0] {
            assert!(price(3, 2, 1, bad).is_none());
        }
        for (items, size, rollouts) in [(0, 1, 1), (1, 0, 1), (1, 1, 0)] {
            assert!(price(items, size, rollouts, 1.0).is_none());
        }
    }
}
