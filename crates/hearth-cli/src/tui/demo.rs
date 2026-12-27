use chrono::Utc;
use clap::ValueEnum;
use hearth_client::api::{EscrowView, JobStatus, MemberStatus, ShardCounts};
use hearth_core::EscrowStatus;

use super::state::{Data, Link, Supply};

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Scene {
    First,
    Idle,
    Active,
    Several,
    Draft,
    Publication,
    Worker,
    Offline,
    Stop,
}

impl Scene {
    pub fn data(self) -> Data {
        let mut data = Data::empty(Link::Online);
        if matches!(self, Self::First) {
            return Data::empty(Link::Setup);
        }
        data.observed = Some(Utc::now());
        data.member = Some(MemberStatus {
            member_id: "Ren@Circle".into(),
            balance_ncu: 8.25,
            reserved_ncu: 0.0,
            open_cases: 0,
            suspended: false,
        });
        if !matches!(self, Self::Idle | Self::Worker) {
            data.jobs.push(example("J42", 10, 6));
        }
        if matches!(self, Self::Draft | Self::Publication | Self::Stop) {
            data.proposals.push("D7".into());
        }
        match self {
            Self::Offline => {
                data.link = Link::Offline;
                data.observed = Some(Utc::now() - chrono::Duration::minutes(2));
            }
            Self::Worker => data.supply = Supply::Running,
            Self::Stop => data.supply = Supply::Stopping,
            Self::Several => {
                let mut other = example("J43", 1, 0);
                other.submitted_at = data.jobs[0].submitted_at - chrono::Duration::hours(1);
                data.jobs.push(other);
            }
            Self::Publication => {
                let job = &mut data.jobs[0];
                job.shards.open = 0;
                job.shards.verified = 10;
                job.shards.audited = 9;
                job.closed_at = data.observed;
                job.artifact_sha256 = Some("a".repeat(64));
                job.escrow.deadline = Some(Utc::now() + chrono::Duration::hours(72));
            }
            _ => {}
        }
        data
    }
}

pub fn advance(data: &mut Data, id: Option<&str>) {
    if data.supply == Supply::Stopping {
        data.supply = Supply::Off;
        return;
    }
    if data.link != Link::Online {
        return;
    }
    let Some(job) = data
        .jobs
        .iter_mut()
        .find(|j| id.is_none_or(|id| j.job_id == id) && j.shards.open > 0)
    else {
        return;
    };
    let time = Utc::now();
    data.observed = Some(time);
    let counts = &mut job.shards;
    counts.open -= 1;
    counts.verified += 1;
    counts.audited = if job.job_id == "J44" {
        counts.verified
    } else {
        counts.verified.saturating_sub(1)
    };
    if counts.open == 0 {
        job.closed_at = Some(time);
        job.artifact_sha256 = Some("a".repeat(64));
        job.escrow.deadline = Some(time + chrono::Duration::hours(72));
    }
}

pub fn add_draft(data: &mut Data) {
    if data.link == Link::Online && data.proposals.is_empty() && data.job("J44").is_none() {
        data.proposals.push("D7".into());
    }
}

pub fn example(id: &str, total: u32, verified: u32) -> JobStatus {
    JobStatus {
        job_id: id.to_owned(),
        name: if id != "J43" {
            "Arithmetic evaluation"
        } else {
            "Reasoning baseline   /   \u{6771}\u{4eac} Cafe\u{0301}"
        }
        .into(),
        requester_id: "Ren@Circle".into(),
        submitted_at: Utc::now(),
        cancelled: false,
        closed_at: None,
        shards: ShardCounts {
            total,
            open: total - verified,
            verified,
            audited: verified.saturating_sub(1),
            failed: 0,
            doubtful: 0,
        },
        given_up: 0,
        artifact_sha256: None,
        escrow: EscrowView {
            status: EscrowStatus::Locked,
            locked_ncu: if id == "J44" {
                1.0
            } else {
                0.15 * f64::from(total)
            },
            publish_target: "hf://datasets/example/math".into(),
            deadline: None,
            claim: None,
            problem: None,
        },
    }
}

pub const WRITERS: [(&str, &str); 4] = [
    ("Jo", "M4 Max   24 GiB   1/2 free   ready"),
    ("Mina", "M3 Pro   16 GiB   0/1 free   full"),
    ("Kai", "M2 Max   20 GiB   1/1 free   ready"),
    ("Nao", "M4            -          -   expired"),
];

pub fn network(out: &mut Vec<String>) {
    out.push("    Circle  <======  mutual approval  ======>  Studio".into());
    out.push(String::new());
    for (name, detail) in WRITERS {
        out.push(format!("    {name:<10}  {detail}"));
    }
}

pub fn job(out: &mut Vec<String>, job: &JobStatus) {
    if job.shards.open > 0 && job.job_id == "J42" {
        out.push(String::new());
        out.push("  Circle  ----->  Studio      Writer     Shard     Stage".into());
        let shard = job.shards.verified + 1;
        let (active, next) = if shard % 2 == 1 {
            ("Jo", "Mina")
        } else {
            ("Mina", "Jo")
        };
        out.push(format!(
            "                              {active:<10} #{shard:02}       running"
        ));
        if job.shards.open > 1 {
            out.push(format!(
                "                              {next:<10} #{:02}       leased",
                shard + 1
            ));
        }
    }
}
