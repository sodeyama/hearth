//! What follows for members who turned out to be wrong (RFC-0002 §5.3).

/// With this many open cases, a member gets no more work.
const TOO_MANY_CASES: u32 = 3;

/// How far a Guild relies on what one of its members hands in.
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
