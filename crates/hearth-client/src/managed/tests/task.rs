use super::*;

pub(super) fn writer() -> Task {
    Task {
        job: token(10),
        manifest: hash(11),
        shard: 0,
        role: Role::Generate,
        slot: token(14),
        start: 0,
        end: 4,
        runtime: format!("hearth/mlx-lm@sha256:{}", hash(12)),
        dataset: hash(15),
        model: hash(16),
        max_output_bytes: 65536,
        rules: 1,
        audit: "likelihood".into(),
        pricing: 3,
        quote: 1.25,
        writer_output: String::new(),
        sample: vec![],
    }
}

fn scoring() -> Task {
    Task {
        role: Role::Score,
        slot: token(19),
        quote: 0.75,
        writer_output: hash(20),
        sample: vec![0, 3],
        ..writer()
    }
}

pub(super) fn output() -> Commitment {
    writer()
        .result(b"sample\n", &[("pass_rate", 0.25)], &[])
        .unwrap()
}

#[test]
fn canonical_bytes_include_lengths_and_metric_and_score_order() {
    let vectors: Value = serde_json::from_str(include_str!("task.json")).unwrap();
    assert_eq!(vectors["task"]["reference"], writer().digest().unwrap());
    assert_eq!(vectors["scoring"]["reference"], scoring().digest().unwrap());
    let out = output();
    assert_eq!(vectors["result"]["reference"], out.digest());
    assert_eq!(out.bytes(), 192);
    let scores = [(0, [1.5, -2.5].into()), (3, [4.0, 2.125].into())];
    let assessed = scoring().result(&[], &[], &scores).unwrap();
    assert_eq!(vectors["scores"]["reference"], assessed.digest());
    assert!(writer().result(&[], &[], &scores).is_none());
    assert!(scoring().result(b"text", &[], &scores).is_none());
    for invalid in [
        [(0, scores[0].1), (1, scores[1].1)],
        [scores[0], scores[0]],
        [scores[1], scores[0]],
        [(0, [f64::NAN, 1.0].into()), scores[1]],
    ] {
        assert!(scoring().result(&[], &[], &invalid).is_none())
    }
}

#[test]
fn the_signed_task_is_fixed_before_a_result_is_received() {
    let task = writer();
    for bad in [
        Task {
            quote: f64::INFINITY,
            ..task.clone()
        },
        Task {
            pricing: 0,
            ..task.clone()
        },
        Task {
            sample: vec![0],
            ..task.clone()
        },
        Task {
            audit: "rerun".into(),
            ..task.clone()
        },
        Task {
            max_output_bytes: 67_108_865,
            ..task.clone()
        },
        Task {
            end: 0,
            ..task.clone()
        },
        Task {
            writer_output: hash(20),
            ..task.clone()
        },
        Task {
            sample: vec![1, 1],
            ..scoring()
        },
    ] {
        assert!(bad.digest().is_none())
    }
    for bad in [
        vec![("b", 0.0), ("a", 0.0)],
        vec![("a", 0.0), ("a", 0.0)],
        vec![("a", f64::NAN)],
    ] {
        assert!(task.result(b"bytes", &bad, &[]).is_none())
    }
    assert!(task.result(&vec![1; 65536], &[], &[]).is_some());
    assert!(task.result(&vec![1; 65537], &[], &[]).is_none());
    for changed in [
        Task {
            quote: 1.50,
            ..task.clone()
        },
        Task {
            slot: token(51),
            ..task.clone()
        },
        Task {
            pricing: 4,
            ..task.clone()
        },
        Task {
            dataset: hash(41),
            ..task.clone()
        },
    ] {
        let altered = changed
            .result(b"sample\n", &[("pass_rate", 0.25)], &[])
            .unwrap();
        assert_ne!(output(), altered);
    }
}
