use super::*;

#[tokio::test]
async fn releasing_input_requires_the_same_unit_and_both_current_decisions() {
    let mut lab = Pilot::open(1).await;
    let home = &lab.home;
    let node = &mut lab.nodes[0];
    let (mut book, held, request, reply) = node.poll(home, &lab.plan, 1);
    let source = || Assignment {
        home,
        plan: &lab.plan,
        request: &request,
        reply: &reply,
    };
    let state = Cell::new(State::Ready);
    let mut guard = Backend {
        node,
        state: &state,
        starts: 0,
    };
    let unit = [59; 32];
    let target = source()
        .before_inputs(&mut book, held, &mut guard)
        .unwrap()
        .prepare(&mut book, unit)
        .unwrap()
        .launch(&mut book)
        .unwrap();
    let count = Cell::new(0);
    let enter = |target, book: &mut Book, other: &Backend<'_>| {
        source().under_hold(book, other, target, |run, id| {
            assert_eq!(unit, id);
            assert_eq!(run.request, &request);
            let mut other = Book::open(&node.local).unwrap();
            assert!(
                other
                    .db
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .is_err()
            );
            let mut guild = Connection::open(home.config().data_dir.join("guild.db")).unwrap();
            guild.busy_timeout(Duration::ZERO).unwrap();
            assert!(
                guild
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .is_err()
            );
            count.set(count.get() + 1);
            Ok(())
        })
    };
    for blocked in [
        State::Off,
        State::Stale,
        State::Memory,
        State::Runtime,
        State::Lost,
        State::Expired,
    ] {
        state.set(blocked);
        assert!(enter(target, &mut book, &guard).is_err());
    }
    assert_eq!(count.get(), 0);
    state.set(State::Ready);
    for different in [
        Target {
            unit: Some([60; 32]),
            ..target
        },
        Target {
            attempt: Some([61; 32]),
            ..target
        },
        Target {
            attempt: None,
            ..target
        },
        Target {
            unit: None,
            ..target
        },
    ] {
        assert!(enter(different, &mut book, &guard).is_err());
    }
    assert_eq!(count.get(), 0);
    enter(target, &mut book, &guard).unwrap();
    assert_eq!(count.get(), 1);
    home.withdraw_permission(&node.consent.host, &request.poll.body.offer)
        .unwrap();
    assert!(enter(target, &mut book, &guard).is_err());
    assert_eq!(count.get(), 1);
}

#[tokio::test]
async fn a_confirmed_exit_closes_the_input_gate_even_before_handback() {
    let mut lab = Pilot::open(1).await;
    let home = &lab.home;
    let node = &mut lab.nodes[0];
    let (mut book, held, request, reply) = node.poll(home, &lab.plan, 1);
    let source = || Assignment {
        home,
        plan: &lab.plan,
        request: &request,
        reply: &reply,
    };
    let mut guard = Backend {
        node,
        state: &Cell::new(State::Ready),
        starts: 0,
    };
    let target = source()
        .before_inputs(&mut book, held, &mut guard)
        .unwrap()
        .prepare(&mut book, [55; 32])
        .unwrap()
        .launch(&mut book)
        .unwrap();
    source()
        .under_hold(&mut book, &guard, target, |_, _| Ok(()))
        .unwrap();
    let exit = Exit {
        target,
        ending: Ending::Reaped,
        proof: [77; 32],
    };
    let mut custody = super::super::evidence::custodian(node, exit);
    book.record_exit(&target.reservation, &custody).unwrap();
    assert!(
        source()
            .under_hold(&mut book, &guard, target, |_, _| panic!())
            .is_err()
    );
    book.hand_back(&target.reservation, &mut custody).unwrap();
    assert!(
        source()
            .under_hold(&mut book, &guard, target, |_, _| panic!())
            .is_err()
    );
}
