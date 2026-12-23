//! Publish targets, and what follows from checking a report.

use chrono::{DateTime, Duration, TimeZone, Utc};
use hearth_core::{Finding, PublishTarget, ReportVerdict, judge_report};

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

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap()
}

fn refuted() -> Finding {
    Finding::Refuted("wrong".to_string())
}

fn undecided() -> Finding {
    Finding::Undecided("no answer".to_string())
}

fn forfeits(finding: Finding, age: Duration, deadline: Option<DateTime<Utc>>) -> bool {
    matches!(
        judge_report(finding, t0(), deadline, t0() + age),
        ReportVerdict::Forfeit { .. }
    )
}

#[test]
fn a_confirmed_report_settles_even_long_after_the_deadline() {
    let deadline = Some(t0() + Duration::hours(1));
    let verdict = judge_report(
        Finding::Confirmed,
        t0(),
        deadline,
        t0() + Duration::days(90),
    );
    assert_eq!(verdict, ReportVerdict::Settle);
}

#[test]
fn a_false_report_does_not_save_the_collateral_for_long() {
    let day = Duration::hours(24);
    let minute = Duration::minutes(1);
    // Reported in the last minute: a day to make it true, and no more.
    let deadline = Some(t0() + minute);
    assert!(!forfeits(refuted(), day - minute, deadline));
    assert!(forfeits(refuted(), day, deadline));
    // Reported long before: the deadline decides.
    let deadline = Some(t0() + day * 3);
    assert!(!forfeits(refuted(), day * 3, deadline));
    assert!(forfeits(refuted(), day * 3 + minute, deadline));
    assert!(!forfeits(refuted(), day * 365, None));
}

#[test]
fn an_outage_never_costs_the_collateral() {
    let deadline = Some(t0() + Duration::hours(1));
    assert!(forfeits(refuted(), Duration::days(90), deadline));
    assert!(!forfeits(undecided(), Duration::days(90), deadline));
}

#[test]
fn checks_become_rarer_as_a_report_ages() {
    let mut now = t0();
    let mut pauses = Vec::new();
    while now < t0() + Duration::hours(24) {
        let verdict = judge_report(undecided(), t0(), None, now);
        let ReportVerdict::CheckAgain { at, problem } = verdict else {
            panic!("{verdict:?}");
        };
        assert_eq!(problem, "no answer");
        pauses.push((at - now).num_minutes());
        now = at;
    }
    assert_eq!(pauses, [1, 1, 2, 4, 8, 16, 32, 64, 128, 256, 360, 360, 360]);
}
