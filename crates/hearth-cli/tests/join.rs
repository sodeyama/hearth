use hearth_client::{
    Credentials,
    introduction::{self, Application, Choice, Decision, Record, Signed},
};
use hearth_core::SecretKey;
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn the_applicant_controls_the_exact_recipient_audience_and_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let applicant = Credentials::new(
        "github:alice",
        "home.example",
        SecretKey::from_seed([1; 32]),
    );
    applicant.create(&root.join("identity")).unwrap();
    let broker = SecretKey::from_seed([2; 32]);
    let peer = SecretKey::from_seed([3; 32]);
    let public = broker.public_key();
    let secret = applicant.key.to_secret_hex();
    let run = |action: &str, pin: &str, args: &[&str], code: i32| -> Value {
        let result = Command::new(env!("CARGO_BIN_EXE_hearth"))
            .env_clear()
            .current_dir(root)
            .args([
                "join",
                action,
                "--identity",
                "identity",
                "--broker-key",
                pin,
                "--json",
            ])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(code));
        assert!(result.stderr.is_empty());
        let raw = String::from_utf8(result.stdout).unwrap();
        assert!(!raw.contains(&secret));
        let value: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["version"], 1);
        assert_eq!(value["ok"], code == 0);
        value
    };
    let partner = format!("away.example={}", peer.public_key());
    let plan = run(
        "plan",
        &public,
        &["--out", "plan", "--partner", &partner],
        0,
    );
    let reference = plan["reference"].as_str().unwrap();
    let notice = plan["notice"].as_str().unwrap();
    assert!(notice.contains("even if declined") && notice.contains("published work private"));
    assert_eq!(plan["application"]["audience"][0]["domain"], "away.example");
    let sign = [
        "--plan",
        "plan",
        "--approve",
        reference,
        "--out",
        "application",
    ];
    run("sign", &peer.public_key(), &sign, 2);
    let original = fs::read(root.join("plan")).unwrap();
    let mut altered: Application = introduction::decode(&original).unwrap();
    altered.audience.clear();
    fs::write(root.join("plan"), serde_json::to_vec(&altered).unwrap()).unwrap();
    run("sign", &public, &sign, 2);
    assert!(!root.join("application").exists());
    fs::write(root.join("plan"), original).unwrap();
    run("sign", &public, &sign, 0);
    run("sign", &public, &sign, 3);
    let app: Signed<Application> = introduction::read(&root.join("application")).unwrap();
    assert!(app.valid());
    assert_eq!(app.body.reference(), reference);
    for name in ["plan", "application"] {
        assert!(
            !fs::read_to_string(root.join(name))
                .unwrap()
                .contains(&secret)
        );
    }
    let verify = ["--application", "application", "--decision", "reply"];
    let decision = Decision {
        application: reference.into(),
        choice: Choice::Decline,
        decided: app.body.issued,
    };
    introduction::create(&root.join("reply"), &decision.clone().sign(&peer).unwrap()).unwrap();
    run("verify", &public, &verify, 5);
    fs::write(
        root.join("reply"),
        serde_json::to_vec(&decision.sign(&broker).unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(run("verify", &public, &verify, 0)["decision"], "decline");
    assert_eq!(root.read_dir().unwrap().count(), 4);
}
