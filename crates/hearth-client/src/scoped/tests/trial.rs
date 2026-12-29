use super::*;

#[test]
fn an_appointment_cannot_be_replayed_for_a_different_requester_or_offering_member() {
    let lab = rehearsal::Lab::new();
    let mut trial = Trial {
        selection: lab.s,
        budget: lab.budget,
        approval: lab.approval,
    };
    let writer = trial.selection.route.willing.body.writer.clone();
    let requester = lab.file.requester();
    let check = |t: &Trial, me: &Account, who: &Account| {
        t.replay(&lab.file, 98100, Some(&lab.doc), me, who, 140000)
            .is_some()
    };
    assert!(check(&trial, requester, &writer));
    assert!(!check(&trial, &writer, &writer));
    assert!(!check(&trial, requester, requester));
    trial.selection.choice.body.shard += 1;
    assert!(!check(&trial, requester, &writer));
}
