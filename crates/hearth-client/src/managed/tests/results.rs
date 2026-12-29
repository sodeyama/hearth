use super::*;
use hearth_core::{Completion, FinishReason, ShardEncoder, ShardOutput};

pub(super) fn output(n: u32) -> ShardOutput {
    let answer = Completion {
        text: "yes".into(),
        tokens: None,
        finish_reason: FinishReason::Stop,
    };
    ShardEncoder {
        items: 0..n,
        rollouts_per_prompt: 1,
        verifier: None,
    }
    .encode(&vec![answer; n as usize])
    .unwrap()
}

#[test]
fn recheck_output_count_order_labels_and_metrics_before_drawing() {
    let j = manifest::approved();
    let w = manifest::writer(&j);
    let out = output(4);
    let check = |o: &ShardOutput| j.check_writing(&w, o, &[]);
    let checked = check(&out).unwrap();
    assert!(checked.restore_draw(&[0, 1, 3]).is_none());
    assert!(checked.restore_draw(&[0, 1, 2, 3]).is_some());
    assert!(checked.draw(|| Some(1.0)).is_none());
    assert!(checked.draw(|| None).is_none());
    assert!(check(&output(3)).is_none());
    assert!(check(&output(5)).is_none());
    assert!(j.check_writing(&w, &out, &[2.0]).is_none());
    let mut changed = out.clone();
    changed.metrics.insert("pass_rate".into(), 1.0);
    assert!(check(&changed).is_none());
    let mut changed = out.clone();
    changed.bytes.pop();
    assert!(check(&changed).is_none());
    let mut changed = out.clone();
    changed.bytes = String::from_utf8(out.bytes)
        .unwrap()
        .replace("\"item\":1", "\"item\":2")
        .into_bytes();
    assert!(check(&changed).is_none());
}

#[test]
fn an_alternative_possible_draw_does_not_match_the_recorded_one() {
    let raw = manifest::RAW
        .replace("items = 16", "items = 130")
        .replace("size = 4", "size = 130");
    let j = manifest::authorizes(&raw).unwrap();
    let w = Task {
        end: 130,
        ..manifest::writer(&j)
    };
    let checked = j.check_writing(&w, &output(130), &[]).unwrap();
    let draw = checked.draw(|| Some(0.0)).unwrap();
    let other = checked.draw(|| Some(0.99)).unwrap();
    assert_ne!(draw.places(), other.places());
    let task = Task {
        role: Role::Score,
        slot: token(99),
        sample: draw.places().to_vec(),
        writer_output: draw.output().into(),
        quote: j.quote(Some(draw.places().len() as u32)),
        ..w
    };
    let mut scores: Vec<_> = task
        .sample
        .iter()
        .map(|&i| (i, [0.0, 0.0].into()))
        .collect();
    let result = j.check_scores(&task, &draw, &scores).unwrap();
    assert!(result.draw(|| Some(0.1)).is_none());
    assert!(j.check_scores(&task, &other, &scores).is_none());
    let provider = Account {
        member: "github:bob@home.example".into(),
        key: key(47).public_key(),
        ..owner()
    };
    let offers = [Offer {
        owner: provider.clone(),
        ..offer(0)
    }
    .sign(&key(3))
    .unwrap()];
    let order = Order {
        provider: provider.clone(),
        role: Role::Score,
        job: j.id().into(),
        manifest: j.digest().into(),
        ..order(&offers)
    }
    .sign(&key(47))
    .unwrap();
    let grant = Grant {
        order: order.body.reference(),
        offer: offers[0].body.reference(),
        task: task.digest().unwrap(),
        ..grant::assigned().2.body
    }
    .sign(&key(1))
    .unwrap();
    let assignment = Assignment {
        job: &j,
        basis: Basis::Scoring(&draw),
        order: &order,
        offers: &offers,
        grant: &grant,
        task: &task,
    };
    assert!(assignment.selected(&provider).is_some());
    assert!(
        Assignment {
            basis: Basis::Scoring(&other),
            ..assignment
        }
        .selected(&provider)
        .is_none()
    );
    assert!(
        Assignment {
            basis: Basis::Generation(&token(9)),
            ..assignment
        }
        .selected(&provider)
        .is_none()
    );
    let mut wrong = task.clone();
    wrong.writer_output = hash(30);
    assert!(j.check_scores(&wrong, &draw, &scores).is_none());
    scores.swap(0, 1);
    assert!(j.check_scores(&task, &draw, &scores).is_none());
}
