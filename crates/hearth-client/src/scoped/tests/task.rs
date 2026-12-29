use super::*;
use hearth_core::{Completion, FinishReason, ShardEncoder, ShardOutput};

pub(super) fn output() -> ShardOutput {
    let answer = Completion {
        text: "yes".into(),
        tokens: None,
        finish_reason: FinishReason::Stop,
    };
    ShardEncoder {
        items: 0..4,
        rollouts_per_prompt: 1,
        verifier: None,
    }
    .encode(&vec![answer; 4])
    .unwrap()
}

#[test]
fn use_only_the_exact_approved_range_and_check_every_position_and_price() {
    let (file, s, _) = selection::selected();
    let job = file.verify(file.requester(), 98100).unwrap();
    let out = output();
    let writer = job.writing_task(&s).unwrap();
    assert_eq!((writer.start, writer.end), (0, 4));
    assert_eq!(writer.slot, s.choice.body.lease);
    let result = job.check_writing(&s, &out, &[]).unwrap();
    let sample = result.draw(|| Some(0.0)).unwrap();
    assert_eq!(sample.places(), &[0, 1, 2, 3]);
    assert!(result.restore_draw(&[0, 1, 1, 3]).is_none());
    assert!(
        job.scoring_task(&s, &sample, &writer.runtime, &writer.slot)
            .is_none()
    );
    let slot = "22".repeat(16);
    assert!(job.scoring_task(&s, &sample, "other", &slot).is_none());
    let task = job
        .scoring_task(&s, &sample, &writer.runtime, &slot)
        .unwrap();
    let mut scores: Vec<_> = task
        .sample
        .iter()
        .map(|&i| (i, [0.0, 0.0].into()))
        .collect();
    assert!(job.check_scores(&s, &sample, &task, &scores).is_some());
    for change_lease in [false, true] {
        let mut retry = s.clone();
        retry.choice.body.attempt += 1;
        if change_lease {
            retry.choice.body.lease = "33".repeat(16);
        }
        retry.choice = retry.choice.body.sign(&key(10)).unwrap();
        let current = job.check_writing(&retry, &out, &[]).unwrap();
        assert!(
            job.scoring_task(&retry, &sample, &writer.runtime, &slot)
                .is_none()
        );
        assert!(job.check_scores(&retry, &sample, &task, &scores).is_none());
        let fresh = current.restore_draw(sample.places()).unwrap();
        let next = job
            .scoring_task(&retry, &fresh, &writer.runtime, &"44".repeat(16))
            .unwrap();
        assert!(job.check_scores(&retry, &fresh, &next, &scores).is_some());
        assert!(job.check_scores(&s, &fresh, &next, &scores).is_none());
    }
    scores.swap(0, 1);
    assert!(job.check_scores(&s, &sample, &task, &scores).is_none());
    scores.swap(0, 1);
    let mut wrong = task.clone();
    wrong.quote = wrong.quote.next_up();
    assert!(job.check_scores(&s, &sample, &wrong, &scores).is_none());
    let mut other = s.clone();
    other.choice.body.shard = 1;
    other.choice = other.choice.body.sign(&key(10)).unwrap();
    assert!(job.check_writing(&other, &out, &[]).is_none());
    assert!(job.check_scores(&other, &sample, &task, &scores).is_none());
    let mut fake = out.clone();
    fake.metrics.insert("pass_rate".into(), 0.0);
    assert!(job.check_writing(&s, &fake, &[]).is_none());
    let mut truncated = out;
    truncated.bytes.pop();
    assert!(job.check_writing(&s, &truncated, &[]).is_none());
}
