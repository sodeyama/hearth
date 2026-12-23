//! Publish targets.

use hearth_core::PublishTarget;

#[test]
fn a_target_names_one_repository_or_record() {
    let name = || "lab/results-1.0_b".to_string();
    for (uri, target) in [
        (
            "hf://datasets/lab/results-1.0_b",
            PublishTarget::HuggingFaceDataset(name()),
        ),
        (
            "https://huggingface.co/datasets/lab/results-1.0_b",
            PublishTarget::HuggingFaceDataset(name()),
        ),
        (
            "hf://lab/results-1.0_b",
            PublishTarget::HuggingFaceModel(name()),
        ),
        (
            "https://huggingface.co/lab/results-1.0_b",
            PublishTarget::HuggingFaceModel(name()),
        ),
        ("github://lab/results-1.0_b", PublishTarget::GitHub(name())),
        (
            "https://github.com/lab/results-1.0_b",
            PublishTarget::GitHub(name()),
        ),
        (
            "zenodo://1234567",
            PublishTarget::Zenodo("1234567".to_string()),
        ),
        (
            "https://zenodo.org/records/1234567",
            PublishTarget::Zenodo("1234567".to_string()),
        ),
    ] {
        assert_eq!(PublishTarget::parse(uri), Some(target), "{uri}");
    }
}

#[test]
fn a_target_that_nobody_could_check_is_refused() {
    for uri in [
        "",
        "hf://",
        "hf://lab",
        "hf://datasets/lab",
        "hf://spaces/lab/demo",
        "hf://lab/results/tree/main",
        "hf://lab/results@main",
        "hf://lab/../other",
        "hf://lab/results?x=1",
        "hf://lab/results#x",
        "hf://lab/res ults",
        "hf:///results",
        "HF://lab/results",
        "http://huggingface.co/lab/results",
        "https://huggingface.co.evil.example/lab/results",
        "https://evil.example/lab/results",
        "github://lab/results/",
        "github://lab/.git",
        "https://github.com/lab/results/tree/main/data",
        "zenodo://",
        "zenodo://10.5281/zenodo.1234567",
        "s3://bucket/results",
    ] {
        assert_eq!(PublishTarget::parse(uri), None, "{uri}");
    }
}

#[test]
fn a_revision_cannot_move() {
    let commit = "960448f73503112d4226baeb8eb41d3fb5ae2506";
    for uri in [
        "hf://datasets/lab/results",
        "hf://lab/results",
        "github://lab/results",
    ] {
        let target = PublishTarget::parse(uri).unwrap();
        assert!(target.accepts_revision(commit), "{uri}");
        for revision in ["", "main", "v1.0", "960448f", &commit.to_uppercase()] {
            assert!(!target.accepts_revision(revision), "{uri} {revision}");
        }
    }
    let record = PublishTarget::parse("zenodo://1234567").unwrap();
    assert!(record.accepts_revision("1234568"));
    assert!(!record.accepts_revision(" "));
}
