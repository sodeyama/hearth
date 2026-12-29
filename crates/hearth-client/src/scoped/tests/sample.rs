use super::*;

pub(super) fn sample(r: &Replay<'_>, w: &Testimony) -> Signed<Sample> {
    r.draw_sample(w, &task::output(), &[], 128000, || Some(0.5))
        .unwrap()
        .sign(&key(10))
        .unwrap()
}

#[test]
fn home_acceptance_pins_the_original_observation_bytes_and_one_possible_draw() {
    let l = rehearsal::Lab::new();
    let r = l.replay();
    let o = task::output();
    let w = written::report(&r);
    let s = sample(&r, &w);
    let a = r.received(&w, &o, &[], &s).unwrap();
    assert_eq!(a.draw().places(), &[0, 1, 2, 3]);
    assert_eq!(a.draw().output(), w.writer.body.output);
    assert!(r.draw_sample(&w, &o, &[], 126999, || Some(0.0)).is_none());
    assert!(r.draw_sample(&w, &o, &[], 137000, || Some(0.0)).is_none());
    for bad in [
        Sample {
            accepted: 126999,
            ..s.body.clone()
        },
        Sample {
            written: w.writer.body.task.clone(),
            ..s.body.clone()
        },
        Sample {
            places: vec![0, 1, 2],
            ..s.body.clone()
        },
        Sample {
            places: vec![1, 0, 2, 3],
            ..s.body.clone()
        },
        Sample {
            places: vec![0, 1, 1, 3],
            ..s.body.clone()
        },
    ] {
        let changed = bad.sign(&key(10)).unwrap();
        assert!(r.received(&w, &o, &[], &changed).is_none());
    }
    let bad = s.body.clone().sign(&key(20)).unwrap();
    assert!(r.received(&w, &o, &[], &bad).is_none());
}
