use super::*;
use hearth_client::{
    invitation::{Endpoint, Operation, Transcript},
    scoped::{Decision, Refusal, Route, Willing, relationship},
};

pub(super) fn link(a: &Broker, b: &Broker) -> Transcript {
    let left = a.admission_home().unwrap();
    let right = b.admission_home().unwrap();
    let draft = a
        .propose_introduction(
            format!("https://{}/", left.domain),
            Endpoint {
                guild: right.clone(),
                origin: format!("https://{}/", right.domain),
            },
        )
        .unwrap();
    let tag = draft.invitation.body.reference();
    let first = a
        .record_introduction(&draft, &right.key, &tag, Operation::Approve)
        .unwrap();
    let both = b
        .record_introduction(&first, &left.key, &tag, Operation::Approve)
        .unwrap();
    let active = a
        .record_introduction(&both, &right.key, &tag, Operation::Exchange)
        .unwrap();
    b.record_introduction(&active, &left.key, &tag, Operation::Exchange)
        .unwrap();
    active
}

pub(super) fn route(
    home: &Lab,
    provider: &Lab,
    member: u8,
    doc: Option<&Transcript>,
    s: &Submission,
    t: i64,
) -> Route {
    let writer = Account {
        guild: provider.owner.guild.clone(),
        member: format!("github:member{member}@{}", provider.owner.guild.domain),
        key: key(member).public_key(),
    };
    let tag = relationship(&home.owner.guild, &writer.guild, doc, t).unwrap();
    let willing = Willing {
        review: s.stage.body.review.clone(),
        requester: home.owner.clone(),
        writer,
        runtime: fixture_runtime(provider).to_owned(),
        relationship: tag,
        id: id(member),
        issued: t,
        expires: t + 180_000,
    }
    .sign(&key(member))
    .unwrap();
    let decide = |l: &Lab| {
        Decision {
            willingness: willing.body.reference(),
            issuer: l.owner.guild.clone(),
            ceiling_ncu: 1.25,
            issued: t,
            expires: t + 150_000,
        }
        .sign(l.broker.control_key.as_ref().unwrap())
        .unwrap()
    };
    let partner = doc.map(|_| decide(provider));
    let home = decide(home);
    Route {
        willing,
        home,
        partner,
    }
}

pub(super) fn prepare(home: &Lab, writers: &[Account], n: u8) -> Submission {
    let mut s = plan(home, writers, n);
    s.stage.body.issued = Utc::now().timestamp_millis();
    s.stage = s.stage.body.sign(&key(2)).unwrap();
    home.broker.stage_scoped(&home.owner, &s).unwrap();
    s
}

#[test]
fn the_writer_cannot_use_the_wrong_side_a_terminated_invitation_or_a_declined_route() {
    for domain in ["a.example", "z.example"] {
        let home = Lab::new();
        let provider = Lab::for_domain(domain);
        let a = &home.broker;
        let b = &provider.broker;
        let doc = link(a, b);
        let invite = Some(doc.invitation.body.id.as_str());
        let w = participant(&provider, 41);
        let s = prepare(&home, &[w], 1);
        let now = Utc::now().timestamp_millis();
        let r = route(&home, &provider, 41, Some(&doc), &s, now);
        let job = &s.approval.review.body.job;
        let can = |r: &Route| b.recognizes_scoped_route(a, job, invite, r);
        assert!(can(&r));
        assert!(!b.recognizes_scoped_route(a, job, None, &r));
        assert!(!a.recognizes_scoped_route(a, job, invite, &r));
        let no = Refusal {
            willingness: r.willing.body.reference(),
            signer: key(41).public_key(),
            issued: now,
        }
        .sign(&key(41))
        .unwrap();
        b.refuse_scoped(&r.willing, &no).unwrap();
        assert!(!can(&r));
        let mut revised = route(&home, &provider, 41, Some(&doc), &s, now);
        revised.willing.body.id = id(222);
        revised.willing = revised.willing.body.sign(&key(41)).unwrap();
        assert!(!can(&revised));
        let next = prepare(&home, std::slice::from_ref(&r.willing.body.writer), 2);
        let live = route(
            &home,
            &provider,
            41,
            Some(&doc),
            &next,
            Utc::now().timestamp_millis(),
        );
        let other = &next.approval.review.body.job;
        assert!(b.recognizes_scoped_route(a, other, invite, &live));
        a.record_introduction(
            &doc,
            &provider.owner.guild.key,
            &doc.invitation.body.reference(),
            Operation::End,
        )
        .unwrap();
        assert!(!b.recognizes_scoped_route(a, other, invite, &live));
    }
}

#[test]
fn a_local_writer_needs_a_live_job_and_a_foreign_writer_cannot_also_be_a_home_member() {
    let l = Lab::new();
    let w = participant(&l, 41);
    let b = &l.broker;
    let s = prepare(&l, std::slice::from_ref(&w), 2);
    let job = &s.approval.review.body.job;
    let r = route(&l, &l, 41, None, &s, Utc::now().timestamp_millis());
    assert!(b.recognizes_scoped_route(b, job, None, &r));
    let no = Close {
        job: job.clone(),
        stage: s.stage.body.reference(),
        request: id(201),
        issued: Utc::now().timestamp_millis(),
    }
    .sign(&key(2))
    .unwrap();
    b.close_scoped(&l.owner, &no).unwrap();
    assert!(!b.recognizes_scoped_route(b, job, None, &r));
    let other = Lab::for_domain("z.example");
    let link = link(b, &other.broker);
    let suspect = participant(&other, 41);
    let s = prepare(&l, &[suspect], 3);
    let r = route(
        &l,
        &other,
        41,
        Some(&link),
        &s,
        Utc::now().timestamp_millis(),
    );
    assert!(!other.broker.recognizes_scoped_route(
        b,
        &s.approval.review.body.job,
        Some(&link.invitation.body.id),
        &r
    ));
}
