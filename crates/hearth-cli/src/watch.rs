use std::io;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use clap::Args;
use hearth_core::EscrowStatus;
use serde_json::{Value, json};

use crate::machine::{self, Failure};
use crate::remote::Connection;

#[derive(Debug, Args)]
pub struct Watch {
    #[command(flatten)]
    pub(crate) connection: Connection,
    #[arg(help = "A job ID belonging to the connected member.")]
    job_id: String,
    #[arg(
        long,
        required = true,
        help = "Write versioned observations, one JSON object per line."
    )]
    jsonl: bool,
    #[arg(
        long,
        default_value_t = 3,
        value_parser = clap::value_parser!(u64).range(1..=60),
        help = "Seconds between observations."
    )]
    interval: u64,
    #[arg(
        long,
        help = "Exit after the first observation, including a failed attempt."
    )]
    once: bool,
}

struct Stream {
    id: u64,
    seq: u64,
    last: Option<Value>,
    seen: Option<DateTime<Utc>>,
    stale: bool,
    sent: Instant,
}

impl Stream {
    fn new(id: u64, now: Instant) -> Self {
        Self {
            id,
            seq: 0,
            last: None,
            seen: None,
            stale: false,
            sent: now,
        }
    }

    fn observe(
        &mut self,
        sample: Option<Value>,
        now: Instant,
        time: DateTime<Utc>,
    ) -> Option<Value> {
        let heartbeat = now.duration_since(self.sent) >= Duration::from_secs(30);
        let mut event = match sample {
            Some(job) => {
                self.seen = Some(time);
                if self.last.as_ref() == Some(&job) && !self.stale {
                    if !heartbeat {
                        return None;
                    }
                    json!({"kind":"heartbeat","observed_at":time})
                } else {
                    if self.stale {
                        self.id = self.id.wrapping_add(1);
                        self.seq = 0;
                        self.stale = false;
                    }
                    self.last = Some(job);
                    json!({"kind":"snapshot","job":self.last,"observed_at":time})
                }
            }
            None => {
                if self.stale && !heartbeat {
                    return None;
                }
                self.stale = true;
                json!({"kind":"stale","last_seen":self.seen,"retryable":true})
            }
        };
        self.seq += 1;
        self.sent = now;
        event["stream"] = format!("{:016x}", self.id).into();
        event["seq"] = self.seq.into();
        event["ok"] = (!self.stale).into();
        Some(event)
    }
}

pub fn run(opts: Watch) -> ExitCode {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return Failure::Offline.exit();
    };
    rt.block_on(follow(opts))
}

async fn follow(opts: Watch) -> ExitCode {
    let Ok(client) = opts.connection.open() else {
        return Failure::Unavailable.exit();
    };
    let Ok(id) = getrandom::u64() else {
        return Failure::Offline.exit();
    };
    let mut stream = Stream::new(id, Instant::now());
    let mut wait = opts.interval;
    loop {
        if !opts.connection.still_current(&client) {
            return Failure::Unavailable.exit();
        }
        let (sample, finished) = match machine::bounded(client.own_job(&opts.job_id)).await {
            Ok(j) => {
                wait = opts.interval;
                (
                    Some(machine::job(&j)),
                    j.closed_at.is_some() && j.escrow.status != EscrowStatus::Locked,
                )
            }
            Err(Failure::Offline) if !opts.once => (None, false),
            Err(err) => return err.exit(),
        };
        if !opts.connection.still_current(&client) {
            return Failure::Unavailable.exit();
        }
        if let Some(mut event) = stream.observe(sample, Instant::now(), Utc::now()) {
            event["job_id"] = opts.job_id.clone().into();
            if let Err(err) = machine::emit(event) {
                return if err.kind() == io::ErrorKind::BrokenPipe {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                };
            }
        }
        if finished || opts.once {
            return ExitCode::SUCCESS;
        }
        tokio::time::sleep(Duration::from_secs(wait)).await;
        if stream.stale {
            wait = (wait * 2).min(60);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missed_observations_require_a_fresh_snapshot_even_if_counts_agree() {
        let start = Instant::now();
        let mut stream = Stream::new(2, start);
        let mut sample = |n: u64, value: Option<u32>| {
            stream.observe(
                value.map(|v| json!({"verified":v})),
                start + Duration::from_secs(n),
                DateTime::from_timestamp(n as i64, 0).unwrap(),
            )
        };
        let first = sample(0, Some(2)).unwrap();
        assert_eq!(first["kind"], "snapshot");
        assert_eq!(first["seq"], 1);
        assert!(sample(1, Some(2)).is_none());
        assert_eq!(sample(30, Some(2)).unwrap()["kind"], "heartbeat");
        let stale = sample(35, None).unwrap();
        assert_eq!(stale["seq"], 3);
        assert_eq!(stale["kind"], "stale");
        assert!(stale.get("job").is_none());
        assert!(sample(36, None).is_none());
        let reset = sample(40, Some(2)).unwrap();
        assert_ne!(first["stream"], reset["stream"]);
        assert_eq!(reset["job"], first["job"]);
        assert_eq!(reset["seq"], 1);
        assert_eq!(sample(43, Some(3)).unwrap()["seq"], 2);
    }
}
