use super::*;

#[test]
fn an_inert_unit_and_the_legacy_invocation_share_the_entire_confinement() {
    let dir = tempfile::tempdir().unwrap();
    let options = ContainerOptions {
        image: crate::vllm::IMAGE,
        mounts: &[(dir.path(), "/model")],
        environment: &[("HOME", "/tmp"), ("HF_HUB_OFFLINE", "1")],
        memory_gb: 11,
        gpu: true,
    };
    let unit = std::mem::ManuallyDrop::new(Container {
        name: "unused".into(),
    });
    let legacy = unit.command(&options).unwrap();
    let mut inert = Command::new(DOCKER);
    inert.arg("create");
    let prepared = Container::confined(inert, &options, MAX_SECONDS).unwrap();
    let parts = |cmd: &Command| {
        cmd.as_std()
            .get_args()
            .map(|s| s.to_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let legacy = parts(&legacy);
    let prepared = parts(&prepared);
    assert_eq!(
        &legacy[..7],
        [
            "run",
            "--rm",
            "--interactive",
            "--pull",
            "never",
            "--name",
            "unused"
        ]
    );
    assert_eq!(&legacy[7..], &prepared[1..]);
    let args = &prepared[1..];
    for pair in [
        ["--network", "none"],
        ["--ipc", "private"],
        ["--cap-drop", "ALL"],
        ["--security-opt", "no-new-privileges"],
        ["--env", "HF_HUB_OFFLINE=1"],
        ["--gpus", "device=0"],
        ["--entrypoint", "timeout"],
        ["--signal=KILL", MAX_SECONDS],
    ] {
        assert!(args.windows(2).any(|w| w == pair));
    }
    for opt in [
        "--memory=11g",
        "--memory-swap=11g",
        "--read-only",
        crate::vllm::IMAGE,
    ] {
        assert!(args.iter().any(|a| a == opt));
    }
    assert!(args.iter().any(|a| a.ends_with(",dst=/model,readonly")));
    assert!(!args.iter().any(|a| a == "--user=0:0"));
    assert_eq!(&args[args.len() - 3], crate::vllm::IMAGE);
}
