//! What follows for members who turned out to be wrong (RFC-0002 §5.3), and how a peer
//! earns some trust (RFC-0008 §5.2).

/// With this many open cases, a member or a peer gets no more work.
const TOO_MANY_CASES: u32 = 3;

/// How far a Guild relies on what one of its members, or a peer, hands in.
///
/// Whoever loses a verdict has an open case until an operator closes it. Nothing
/// else does, so good work cannot make up for invented work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// The Guild vouches for them. The job says how much is audited.
    Trusted,
    /// Results only count if somebody else has looked at them.
    Doubted,
    /// The same, and there is no more work until an operator has decided.
    Stopped,
}

impl Standing {
    #[must_use]
    pub fn of(open_cases: u32) -> Self {
        match open_cases {
            0 => Self::Trusted,
            1..TOO_MANY_CASES => Self::Doubted,
            _ => Self::Stopped,
        }
    }
}

/// A text is not always audited if its peer has honestly earned this many times its
/// price under audits.
const TIMES_THE_PRICE: f64 = 50.0;
/// Even then, at least this share of the texts of a peer is audited.
const LOWEST_RATE: f64 = 0.1;

/// What a Guild knows about the texts of a peer. Its members count as one.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PeerRecord {
    /// Price of all texts that passed an audit since an operator last closed a case.
    pub passed_ncu: f64,
    pub open_cases: u32,
}

impl PeerRecord {
    #[must_use]
    pub fn standing(&self) -> Standing {
        Standing::of(self.open_cases)
    }

    /// The share of the texts at this price that is audited. `spot_check_rate` is what the
    /// job asks for.
    ///
    /// The price matters, or a peer could earn trust with cheap shards and spend it on
    /// expensive ones.
    #[must_use]
    pub fn audit_rate(&self, price_ncu: f64, spot_check_rate: f64) -> f64 {
        // Many small amounts do not add up exactly.
        let earned = self.passed_ncu * (1.0 + 1e-9) >= price_ncu * TIMES_THE_PRICE;
        if earned && self.standing() == Standing::Trusted {
            spot_check_rate.max(LOWEST_RATE)
        } else {
            1.0
        }
    }

    /// Two members have scored a text, and it fits. If nobody looked at it, or only one of
    /// them, that proves nothing.
    pub fn text_passed(&mut self, price_ncu: f64) {
        self.passed_ncu += price_ncu;
    }

    /// An operator has looked at a case. The peer starts from the beginning, or whoever
    /// cheats once in a while would keep the trust.
    pub fn close_case(&mut self) {
        self.open_cases = self.open_cases.saturating_sub(1);
        self.passed_ncu = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_third_open_case_stops_a_member() {
        let standings = [0, 1, 2, 3, u32::MAX].map(Standing::of);
        let expected = [
            Standing::Trusted,
            Standing::Doubted,
            Standing::Doubted,
            Standing::Stopped,
            Standing::Stopped,
        ];
        assert_eq!(standings, expected);
    }
}
