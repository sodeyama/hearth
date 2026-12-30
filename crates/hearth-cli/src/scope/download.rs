use super::*;
use hearth_client::{api::MAX_OUTPUT_BYTES, document::Signed, scoped::Artifact};

#[derive(Debug, Args)]
pub(super) struct Check {
    #[command(flatten)]
    request: Public,
    #[arg(long, help = "Requester's original approval for this exact manifest.")]
    approval: PathBuf,
    #[arg(long, help = "Signed home receipt from an isolated rehearsal.")]
    receipt: PathBuf,
    #[arg(
        long,
        help = "Complete local JSONL file to compare. No upload or network access."
    )]
    artifact: PathBuf,
}

impl Check {
    pub(super) fn verify(&self) -> Result<Value, Failure> {
        let me = self.request.account()?;
        let approval: ScopeApproval = document::read(&self.approval).map_err(|_| Failure::Input)?;
        let job = approval
            .verify(&read(&self.request.manifest)?, &me)
            .ok_or(Failure::Input)?;
        let receipt: Signed<Artifact> =
            document::read(&self.receipt).map_err(|_| Failure::Input)?;
        let a = &receipt.body;
        let now = chrono::Utc::now().timestamp_millis();
        if a.bytes == 0
            || a.bytes > MAX_OUTPUT_BYTES as u64
            || a.review != job.draft().review.reference()
            || !receipt.authentic(&me.guild.key)
        {
            return Err(Failure::Input);
        }
        let output = crate::draft::limited(&self.artifact, a.bytes)?;
        if !receipt.confirms_download(&job, output.as_bytes(), now) {
            return Err(Failure::Input);
        }
        let rows = u64::from(job.draft().rollouts_per_prompt)
            * u64::from(job.draft().workload.dataset_items);
        Ok(json!({"ok":true,"state":"trial_bytes_match","job":job.id(),
            "reference":a.reference(),"review":a.review,"sha256":a.digest,"bytes":a.bytes,"rows":rows,
            "shards":a.shards,"completed_ms":a.completed,"retrieved_ms":a.retrieved,"deadline_ms":a.deadline,
            "applied":false,"submitted":false,"reserved":false,"live_eligibility_checked":false,
            "audits_replayed":false,"publication_checked":false,"production_settlement":false,
            "next":"Only the local file and signed trial receipt were compared. No proof of public access or production credit."}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::SecretKey;
    use std::fs;

    #[test]
    fn a_local_match_needs_both_pins_and_exact_bytes_and_does_not_repeat_approval() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| dir.path().join(name);
        let key = |n| SecretKey::from_seed([n; 32]);
        let writer = key(3).public_key();
        let broker = key(1).public_key();
        let author = Credentials::new("github:alice", "home.example", key(2));
        let (base, _) = include_str!("../../../hearth-client/src/managed/tests/owner.toml")
            .split_once("[scheduling.assignment]")
            .unwrap();
        let raw = format!(
            "{base}[scheduling.assignment]\nmode='named'\n[[scheduling.assignment.writers]]\nguild={{domain='home.example',key='{broker}'}}\nmember='github:bob@home.example'\nkey='{writer}'\n"
        );
        let mut check = Check {
            request: Public {
                manifest: file("job.toml"),
                requester: "github:alice@home.example".into(),
                member_key: key(2).public_key(),
                broker_key: broker.clone(),
            },
            approval: file("approval"),
            receipt: file("receipt"),
            artifact: file("output.jsonl"),
        };
        fs::write(&check.request.manifest, &raw).unwrap();
        let me = check.request.account().unwrap();
        let reference = ScopeDraft::preview(&raw, &me).unwrap().review.reference();
        let proof = ScopeApproval::approve(&raw, &author, &broker, &reference).unwrap();
        let job = proof.verify(&raw, &me).unwrap();
        let output = "{\"private\":1}\n".repeat(16);
        let record = Artifact::describe(&job, output.as_bytes(), 3000, 4500).unwrap();
        let receipt = record.clone().sign(&key(1)).unwrap();
        document::create(&check.approval, &proof).unwrap();
        document::create(&check.receipt, &receipt).unwrap();
        fs::write(&check.artifact, &output).unwrap();
        let data = check.verify().unwrap();
        assert_eq!(data["state"], "trial_bytes_match");
        assert_eq!(data["rows"], 16);
        assert_eq!(data["shards"], 4);
        assert_eq!(data["sha256"], record.digest);
        assert_eq!(data["publication_checked"], false);
        assert!(!data.to_string().contains("private"));
        assert!(!data.to_string().contains(&writer));
        check.request.broker_key = key(4).public_key();
        assert!(check.verify().is_err());
        check.request.broker_key = broker;
        check.request.member_key = key(4).public_key();
        assert!(check.verify().is_err());
        check.request.member_key = key(2).public_key();
        fs::write(&check.artifact, output.replace('1', "2")).unwrap();
        assert!(check.verify().is_err());
        fs::write(&check.artifact, format!("{output}\n")).unwrap();
        assert!(check.verify().is_err());
        fs::write(&check.artifact, output).unwrap();
        assert!(check.verify().is_ok());
        fs::write(
            &check.receipt,
            serde_json::to_vec(&record.sign(&key(4)).unwrap()).unwrap(),
        )
        .unwrap();
        assert!(check.verify().is_err());
    }
}
