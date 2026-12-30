use hearth_client::{
    Credentials,
    introduction::{self, Application, Choice, Decision, Record, Signed},
};
use hearth_core::SecretKey;
use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn run(root: &Path, action: &str, args: &[&str], text: &str, code: i32) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_hearth"))
        .env_clear()
        .current_dir(root)
        .args([
            "join",
            action,
            "--identity",
            "identity",
            "--pins-stdin",
            "--json",
        ])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(code));
    assert!(result.stderr.is_empty());
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(!text.contains(&SecretKey::from_seed([1; 32]).to_secret_hex()));
    let reply: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(reply["version"], 1);
    assert_eq!(reply["ok"], code == 0);
    if code != 0 {
        for name in [
            "ed25519:",
            "alice",
            "identity",
            "example",
            "reference",
            "application",
        ] {
            assert!(!text.contains(name));
        }
    }
    reply
}

fn applicant(root: &Path) {
    Credentials::new(
        "github:alice",
        "home.example",
        SecretKey::from_seed([1; 32]),
    )
    .create(&root.join("identity"))
    .unwrap();
}

#[test]
fn explicit_audience_is_bound_to_the_same_identity_through_the_decision() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    applicant(root);
    let broker = SecretKey::from_seed([2; 32]);
    let public = broker.public_key();
    let pin = json!({"guild":"home.example","broker_key":public});
    let mut input = pin.clone();
    input["partners"] = json!([
        {"domain":"west.example","key":SecretKey::from_seed([3;32]).public_key()},
        {"domain":"east.example","key":SecretKey::from_seed([4;32]).public_key()}
    ]);
    let preview = run(root, "plan", &["--out", "plan"], &input.to_string(), 0);
    assert_eq!(preview["application"]["audience"][0], input["partners"][1]);
    assert_eq!(preview["application"]["audience"][1], input["partners"][0]);
    let reference = preview["reference"].as_str().unwrap();
    let sign = ["--plan", "plan", "--approve", reference, "--out", "signed"];
    run(root, "sign", &sign, &input.to_string(), 2);
    let mut changed = pin.clone();
    changed["guild"] = json!("other.example");
    run(root, "sign", &sign, &changed.to_string(), 2);
    changed = pin.clone();
    changed["broker_key"] = input["partners"][0]["key"].clone();
    run(root, "sign", &sign, &changed.to_string(), 2);
    assert!(!root.join("signed").exists());
    assert_eq!(
        run(root, "sign", &sign, &pin.to_string(), 0)["reference"],
        reference
    );
    run(root, "sign", &sign, &pin.to_string(), 3);
    let app: Signed<Application> = introduction::read(&root.join("signed")).unwrap();
    assert!(app.valid());
    let verify = ["--application", "signed", "--decision", "decision"];
    let reply = Decision {
        application: reference.into(),
        choice: Choice::Approve,
        decided: app.body.issued,
    };
    introduction::create(&root.join("decision"), &reply.sign(&broker).unwrap()).unwrap();
    run(root, "verify", &verify, &changed.to_string(), 5);
    run(root, "verify", &verify, &input.to_string(), 2);
    let answer = run(root, "verify", &verify, &pin.to_string(), 0);
    assert_eq!(answer["decision"], "approve");
    assert_eq!(answer["reference"], reference);
    assert_eq!(root.read_dir().unwrap().count(), 4);
}

#[test]
fn an_empty_audience_must_be_explicit_and_one_document_must_fit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    applicant(root);
    let public = SecretKey::from_seed([2; 32]).public_key();
    let other = SecretKey::from_seed([3; 32]).public_key();
    let args = ["--out", "plan"];
    let input = json!({"guild":"home.example","broker_key":public,"partners":[]});
    let one = json!({"domain":"west.example","key":other});
    for partners in [
        Value::Null,
        json!({}),
        json!([["west.example", other]]),
        json!([one, one]),
        json!([{"domain":"west.example","key":other,"extra":5}]),
    ] {
        let mut damaged = input.clone();
        damaged["partners"] = partners;
        run(root, "plan", &args, &damaged.to_string(), 2);
    }
    let text = input.to_string();
    for bad in [
        String::new(),
        json!({"guild":"home.example","broker_key":public}).to_string(),
        json!(["home.example", public, []]).to_string(),
        text.replace("home.example", "other.example"),
        text.replacen('{', "{\"partners\":[],", 1),
        text.replacen('{', "{\"extra\":1,", 1),
        format!("{text}{text}"),
        format!("{text:8193}"),
    ] {
        run(root, "plan", &args, &bad, 2);
    }
    for conflict in [
        vec!["--no-partners"],
        vec!["--broker-key", &public],
        vec!["--partner", "west.example=unknown"],
    ] {
        let ret = Command::new(env!("CARGO_BIN_EXE_hearth"))
            .env_clear()
            .current_dir(root)
            .args([
                "join",
                "plan",
                "--identity",
                "identity",
                "--pins-stdin",
                "--out",
                "plan",
            ])
            .args(conflict)
            .output()
            .unwrap();
        assert_eq!(ret.status.code(), Some(2));
        assert!(ret.stdout.is_empty());
    }
    assert!(!root.join("plan").exists());
    let key_file = root.join("identity");
    let saved = std::fs::read(&key_file).unwrap();
    let mut padded = saved.clone();
    padded.resize(hearth_client::document::LIMIT + 1, b' ');
    std::fs::write(&key_file, padded).unwrap();
    run(root, "plan", &args, &text, 3);
    std::fs::write(&key_file, saved).unwrap();
    #[cfg(unix)]
    {
        let target = root.join("regular");
        std::fs::rename(&key_file, &target).unwrap();
        std::os::unix::fs::symlink(&target, &key_file).unwrap();
        run(root, "plan", &args, &text, 3);
        std::fs::rename(&target, &key_file).unwrap();
    }
    let answer = run(root, "plan", &args, &format!("{text:8192}"), 0);
    assert_eq!(answer["application"]["audience"], json!([]));
}
