use super::*;

pub(super) fn report(r: &Replay<'_>) -> Testimony {
    let o = task::output();
    let t = r.job().writing_task(r.selection()).unwrap();
    let checked = r.job().check_writing(r.selection(), &o, &[]).unwrap();
    let c = checked.commitment();
    let w = Written {
        rehearsal: r.rehearsal().reference(),
        task: t.digest().unwrap(),
        result: c.digest().into(),
        output: crate::auth::sha256_hex(&o.bytes),
        bytes: c.bytes(),
        observed: 127000,
    };
    Testimony {
        writer: w.clone().sign(&key(3)).unwrap(),
        operator: w.sign(&key(20)).unwrap(),
    }
}

#[test]
fn both_public_signers_must_describe_the_same_bytes_role_attempt_and_time() {
    let l = rehearsal::Lab::new();
    let r = l.replay();
    let o = task::output();
    let t = report(&r);
    assert!(r.delivered(&t, &o, &[]).is_some());
    let mut wrong = t.clone();
    wrong.writer = wrong.operator.clone();
    assert!(r.delivered(&wrong, &o, &[]).is_none());
    let w = &t.writer.body;
    for body in [
        Written {
            observed: 137000,
            ..w.clone()
        },
        Written {
            observed: 123999,
            ..w.clone()
        },
        Written {
            output: w.result.clone(),
            ..w.clone()
        },
        Written {
            bytes: o.bytes.len() as u32,
            ..w.clone()
        },
        Written {
            bytes: 0,
            ..w.clone()
        },
        Written {
            rehearsal: r.selection().choice.body.reference(),
            ..w.clone()
        },
    ] {
        let wrong = Testimony {
            writer: body.clone().sign(&key(3)).unwrap(),
            operator: body.sign(&key(20)).unwrap(),
        };
        assert!(r.delivered(&wrong, &o, &[]).is_none());
    }
    let mut other = o;
    other.bytes = String::from_utf8(other.bytes)
        .unwrap()
        .replace("yes", "bad")
        .into_bytes();
    assert!(r.job().check_writing(r.selection(), &other, &[]).is_some());
    assert!(r.delivered(&t, &other, &[]).is_none());
}
