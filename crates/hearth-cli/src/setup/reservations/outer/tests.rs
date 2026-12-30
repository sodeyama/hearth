use super::*;
use crate::setup::reservations::tests::TICKET;

fn pin() -> Allocation {
    Allocation {
        authority: "aa".repeat(32),
        host: "bb".repeat(32),
        account: "cc".repeat(32),
        allocation: "dd".repeat(32),
        generation: "ee".repeat(32),
        pool: hex::encode(TICKET.pool.physical),
        gpu_count: 1,
        begins_ms: TICKET.begins_ms,
        ends_ms: TICKET.ends_ms,
    }
}

fn active(challenge: &str) -> AllocationReply {
    AllocationReply {
        challenge: challenge.into(),
        active: true,
        terms: pin(),
    }
}

#[test]
fn admission_requires_one_matching_pool_and_the_entire_ticket_interval() {
    assert!(OuterWatch::bind(pin(), Reservation { epoch: 0, ..TICKET }).is_none());
    let mut wrong = pin();
    wrong.gpu_count = 2;
    assert!(OuterWatch::bind(wrong, TICKET).is_none());
    for changed in [
        Allocation {
            begins_ms: TICKET.begins_ms + 1,
            ..pin()
        },
        Allocation {
            ends_ms: TICKET.ends_ms - 1,
            ..pin()
        },
        Allocation {
            pool: "ab".repeat(32),
            ..pin()
        },
        Allocation {
            generation: "00".repeat(32),
            ..pin()
        },
        Allocation {
            account: String::new(),
            ..pin()
        },
    ] {
        assert!(OuterWatch::bind(changed, TICKET).is_none());
    }
    let (watch, mut probe) = OuterWatch::bind(pin(), TICKET).unwrap();
    assert!(probe.refresh(|q| Some(active(q))));
    assert!(watch.covers(TICKET));
    assert!(!watch.covers(Reservation { epoch: 3, ..TICKET }));
    drop(probe);
    assert!(!watch.current());
}

#[test]
fn loss_replay_and_replacement_close_even_when_another_good_answer_follows() {
    for n in 0..11 {
        let (watch, mut probe) = OuterWatch::bind(pin(), TICKET).unwrap();
        let mut first = String::new();
        assert!(probe.refresh(|q| {
            first = q.into();
            Some(active(q))
        }));
        assert!(!probe.refresh(|q| {
            let mut a = active(q);
            let next = "ef".repeat(32);
            match n {
                0 => return None,
                1 => a.challenge = first,
                2 => a.active = false,
                3 => a.terms.authority = next,
                4 => a.terms.host = next,
                5 => a.terms.account = next,
                6 => a.terms.allocation = next,
                7 => a.terms.generation = next,
                8 => a.terms.pool = next,
                9 => a.terms.begins_ms -= 1,
                _ => a.terms.ends_ms += 1,
            }
            Some(a)
        }));
        assert!(!probe.refresh(|_| panic!("a lost feed must stay closed")));
        assert!(!watch.covers(TICKET));
        drop(probe);
        assert_eq!(watch.observed_inactive(), n == 2);
        let before = watch.inactive_at();
        assert_eq!(before.is_some(), n == 2);
        assert!(!watch.current());
        assert_eq!(watch.inactive_at(), before);
    }
}

fn inactive(challenge: &str) -> AllocationReply {
    AllocationReply {
        active: false,
        ..active(challenge)
    }
}

#[test]
fn only_a_timely_matched_negative_after_a_live_reply_distinguishes_withdrawal() {
    let start = Instant::now();
    let next = start + Duration::from_millis(1);
    let limit = start + OUTER_LIMIT;
    for n in 0..11 {
        let (gate, feed) = OuterWatch::bind(pin(), TICKET).unwrap();
        if n != 0 {
            assert!(gate.apply("first", start, Some(active("first")), || start));
        }
        assert!(!gate.observed_inactive());
        let mut answer = inactive("next");
        let mut at = next;
        let mut arrived = next;
        match n {
            1 => answer.challenge = "first".into(),
            2 => answer.terms.account = "12".repeat(32),
            3 => answer.terms.generation = "34".repeat(32),
            4 => answer.terms.allocation = "56".repeat(32),
            5 => answer.terms.ends_ms -= 1,
            6 => at = start,
            7 => arrived = start,
            8 => arrived = limit,
            9 => assert!(!gate.check(|| limit)),
            10 => arrived = limit - Duration::from_millis(1),
            _ => (),
        }
        assert!(!gate.apply("next", at, Some(answer), || arrived));
        drop(feed);
        assert!(!gate.check(|| arrived));
        assert!(!gate.apply("late", limit, Some(active("late")), || limit));
        assert!(!gate.apply("late", limit, Some(inactive("late")), || limit));
        assert_eq!(gate.observed_inactive(), n == 10);
    }
}

#[test]
fn a_slow_response_cannot_restart_a_silent_interval() {
    let now = Instant::now();
    let end = now + OUTER_LIMIT;
    let near = end - Duration::from_millis(1);
    let (gate, _feed) = OuterWatch::bind(pin(), TICKET).unwrap();
    assert!(gate.apply("a", now, Some(active("a")), || near));
    assert!(gate.check(|| near));
    assert!(!gate.apply("b", near, Some(active("b")), || end));
    assert!(!gate.check(|| end));
    let (gate, _feed) = OuterWatch::bind(pin(), TICKET).unwrap();
    assert!(!gate.apply("a", now, Some(active("a")), || end));
    let (gate, _feed) = OuterWatch::bind(pin(), TICKET).unwrap();
    assert!(gate.apply("a", now, Some(active("a")), || now));
    assert!(!gate.check(|| end));
    assert!(!gate.apply("b", end, Some(active("b")), || end));
}

#[test]
fn reading_the_probe_can_stall_without_blocking_the_veto() {
    let (watch, mut probe) = OuterWatch::bind(pin(), TICKET).unwrap();
    assert!(probe.refresh(|q| Some(active(q))));
    let (arm, armed) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        probe.refresh(|q| {
            arm.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(2)).unwrap();
            Some(active(q))
        })
    });
    armed.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(!watch.check(|| Instant::now() + OUTER_LIMIT));
    release.send(()).unwrap();
    assert!(!reader.join().unwrap());
    assert!(!watch.current());
}
