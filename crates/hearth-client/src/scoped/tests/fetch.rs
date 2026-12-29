use super::*;

pub(super) fn artifact() -> (ScopedJob, Vec<u8>, Signed<Artifact>) {
    let lab = rehearsal::Lab::new();
    let job = lab.file.verify(lab.file.requester(), 98100).unwrap();
    let d = job.draft();
    let n = d.workload.dataset_items * d.rollouts_per_prompt;
    let output = (0..n)
        .map(|i| format!(r#"{{"item":{i}}}"#) + "\n")
        .collect::<String>()
        .into_bytes();
    let receipt = Artifact::describe(&job, &output, 140000, 180000)
        .unwrap()
        .sign(&key(10))
        .unwrap();
    (job, output, receipt)
}

#[test]
fn an_artifact_is_bound_to_the_authorized_job_exact_bytes_and_original_completion() {
    let (job, mut bytes, receipt) = artifact();
    let who = &job.draft().review.requester;
    let f = Fetch {
        requester: who.clone(),
        review: job.draft().review.reference(),
        request: "31".repeat(16),
        issued: 150000,
    };
    let request = f.clone().sign(&key(2)).unwrap();
    assert!(request.requested(who, &job, 180000));
    assert!(!request.requested(who, &job, 210000));
    assert!(!f.sign(&key(3)).unwrap().requested(who, &job, 180000));
    assert!(receipt.confirms_download(&job, &bytes, 180000));
    assert!(!receipt.confirms_download(&job, &bytes, 179999));
    let late = Artifact::describe(&job, &bytes, 140000, 380000).unwrap();
    assert_eq!(receipt.body.deadline, late.deadline);
    assert_eq!(receipt.body.digest, late.digest);
    let mut wrong = receipt.body.clone();
    wrong.deadline += 1;
    assert!(
        !wrong
            .sign(&key(10))
            .unwrap()
            .confirms_download(&job, &bytes, 180000)
    );
    bytes[0] ^= 1;
    assert!(!receipt.confirms_download(&job, &bytes, 180000));
    bytes.pop();
    assert!(Artifact::describe(&job, &bytes, 140000, 180000).is_none());
}
