//! `hearthd`: run a Guild's broker, administer it, or contribute a machine.

use std::error::Error;
use std::io;
use std::process::ExitCode;
use std::sync::Arc;

use chrono::Utc;
mod invite;
use clap::Parser;
use hearth_client::api::JobStatus;
use hearth_client::introduction::{self, Application, Choice, Record, Signed};
use hearth_core::Identity;
use hearth_daemon::commands::{
    Cli, Command, Decision, GuildArgs, MemberCommand, PeerCommand, PublicationCommand,
    RuntimeCommand,
};
use hearth_daemon::{
    Broker, CaseFile, ForeignJob, GuildConfig, MlxRuntime, PeerBroker, PeerCheck, PeerPublication,
    PublicationDecision, RunnerKind, VllmRuntime, Worker, WorkerConfig, create_missing_broker_key,
    printable, serve,
};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<(), Box<dyn Error>> {
    let now = Utc::now();
    match command {
        Command::Broker(args) => run_broker(open(&args)?)?,
        Command::Invite(args) => invite::run(args)?,
        Command::Worker { config, drain } => {
            let worker = Worker::from_config(&WorkerConfig::load(&config)?)?;
            run_worker(&worker, drain)?;
        }
        Command::Runtime(RuntimeCommand::List) => {
            for (name, runner) in [
                ("dry-run", RunnerKind::DryRun),
                ("mlx-lm", RunnerKind::MlxLm),
                ("vllm", RunnerKind::Vllm),
            ] {
                println!("{name}  {}", runner.reference());
            }
        }
        Command::Runtime(RuntimeCommand::Install { config }) => {
            let config = WorkerConfig::load(&config)?;
            for runtime in &config.runtimes {
                match runtime.runner {
                    RunnerKind::DryRun => continue,
                    RunnerKind::MlxLm => {
                        if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
                            return Err("mlx-lm needs macOS on Apple silicon".into());
                        }
                        MlxRuntime::new(&config.data_dir).install()?;
                    }
                    RunnerKind::Vllm => {
                        if !cfg!(target_os = "linux") {
                            return Err("vllm needs Linux and an NVIDIA GPU".into());
                        }
                        VllmRuntime::new(&config.data_dir, config.vram_gb).install()?;
                    }
                }
                println!("installed {}", runtime.runner.reference());
            }
        }
        Command::Member(MemberCommand::Audience(guild)) => {
            let broker = Broker::open_operator(&guild.config)?;
            let home = broker.admission_home()?;
            println!(
                "{}",
                serde_json::json!({"version": 1, "domain": broker.config().domain,
                "broker_key": home.key, "partners": broker.audience()})
            );
        }
        Command::Member(MemberCommand::Review { guild, application }) => {
            let broker = Broker::open_operator(&guild.config)?;
            let app: Signed<Application> = introduction::read(&application)?;
            let in_window = broker.review_application(&app)?;
            println!(
                "{}",
                serde_json::json!({"version": 1, "state": "review",
                "application": app.body, "reference": app.body.reference(),
                "in_window": in_window,
                "audience_matches": app.body.audience == broker.audience(),
                "notice":"Verify control of the handle and confirm the member key independently before approval."})
            );
        }
        Command::Member(MemberCommand::Decide {
            guild,
            application,
            confirm,
            verified_handle,
            decline,
            out,
        }) => {
            let app: Signed<Application> = introduction::read(&application)?;
            let choice = if decline {
                Choice::Decline
            } else if verified_handle.as_ref() == Some(&app.body.handle) {
                Choice::Approve
            } else {
                return Err("confirm the exact verified handle".into());
            };
            let reply =
                Broker::open_operator(&guild.config)?.decide_application(&app, &confirm, choice)?;
            introduction::create(&out, &reply).map_err(
                |_| "decision saved but could not create the output. Repeat with a new --out path",
            )?;
            println!(
                "{}",
                serde_json::json!({"version":1,"state":"recorded","decision":reply.body})
            );
        }
        Command::Member(MemberCommand::Add {
            guild,
            handle,
            public_key,
        }) => {
            let broker = open(&guild)?;
            let identity = Identity::new(handle, &broker.config().domain, public_key);
            let member_id = identity.canonical_id();
            broker.add_member(identity, now)?;
            println!("vouching for {member_id}");
        }
        Command::Member(MemberCommand::List(guild)) => {
            for member in open(&guild)?.members(now)? {
                println!(
                    "{}  balance={:.2} reserved={:.2} open_cases={}{}",
                    member.member_id,
                    member.balance_ncu,
                    member.reserved_ncu,
                    member.open_cases,
                    if member.suspended { "  SUSPENDED" } else { "" }
                );
            }
        }
        Command::Member(MemberCommand::Cases { guild, handle }) => {
            let broker = open(&guild)?;
            let member_id = format!("{handle}@{}", broker.config().domain);
            print_cases(&member_id, &broker.case_file(&member_id)?);
        }
        Command::Member(MemberCommand::Reinstate { guild, handle }) => {
            let broker = open(&guild)?;
            let member_id = format!("{handle}@{}", broker.config().domain);
            broker.reinstate_member(&member_id)?;
            println!("reinstated {member_id}");
        }
        Command::Peer(PeerCommand::AuditPool {
            guild,
            job,
            shard,
            json,
        }) => {
            let report = GuildConfig::load(&guild.config).ok().and_then(|config| {
                Broker::audit_pool_with_clock(&config, &job, shard, Utc::now).ok()
            });
            let Some(snapshot) = report else {
                if json {
                    println!(
                        "{}",
                        serde_json::json!({"version":1,"ok":false,"error":"unavailable"})
                    );
                }
                return Err(
                    "Cannot inspect this job and primary shard in the current Guild.".into(),
                );
            };
            if json {
                println!("{}", snapshot.report());
            } else {
                println!(
                    "Shard {shard}   observed at {} ms since Unix epoch",
                    snapshot.observed_ms
                );
                println!(
                    "Eligible home auditors: {}   required: {}   shortfall: {}",
                    snapshot.eligible,
                    hearth_core::MEMBERS_PER_AUDIT,
                    snapshot.shortfall()
                );
                println!("One local snapshot. No work authorized.");
            }
        }
        Command::Peer(PeerCommand::Key(args)) => {
            let config = GuildConfig::load(&args.config)?;
            let key = create_missing_broker_key(&config.data_dir)?;
            println!("{}", key.public_key());
        }
        Command::Peer(PeerCommand::List(guild)) => {
            let broker = open(&guild)?;
            for peer in &broker.config().peers {
                let status = broker.peer_status(&peer.domain)?;
                println!(
                    "{}  open_shards={}/{}  cases={}  owed={} NCU{}",
                    peer.domain,
                    status.open_shards,
                    peer.max_open_shards,
                    status.open_cases,
                    status.owed_ncu,
                    if peer.closing { "  CLOSING" } else { "" }
                );
                if status.pending_publications > 0 || status.publication_cases > 0 {
                    println!(
                        "  pending_publications={}  publication_cases={}",
                        status.pending_publications, status.publication_cases
                    );
                }
                if let Some((number, total)) = status.received {
                    println!("  account={number}  promised_by_peer={total} NCU");
                }
                if status.working > 0 || status.delivered_ncu > 0.0 {
                    println!(
                        "  working={}  held={} NCU  delivered={} NCU  written_off={} NCU",
                        status.working,
                        status.held_ncu,
                        status.delivered_ncu,
                        status.written_off_ncu
                    );
                }
                for (member, ncu) in status.earnings {
                    println!("  {member}  earned={ncu} NCU");
                }
            }
        }
        Command::Peer(PeerCommand::Publications {
            guild,
            domain,
            job_id,
            refresh,
        }) => {
            let broker = Arc::new(open(&guild)?);
            if let Some(id) = job_id {
                if refresh {
                    tokio::runtime::Runtime::new()?.block_on(async {
                        broker
                            .refresh_peer_publication(&domain, &id, Utc::now())
                            .await?;
                        broker
                            .check_peer_publication(&domain, &id, Utc::now())
                            .await
                    })?;
                }
                let report = broker.peer_report(&domain, &id)?;
                print_peer_publication(&report.job);
                println!("  target  {:?}", report.manifest.artifact.publish_target);
                println!("  license {:?}", report.manifest.metadata.license);
                if let Some(claim) = report.job.claim {
                    println!("  revision {:?}", claim.revision);
                    println!("  path     {:?}", claim.path);
                    println!("  sha256   {}", claim.sha256);
                }
                for part in report.parts {
                    println!(
                        "  shard={} bytes={} sha256={}",
                        part.shard_index, part.size, part.sha256
                    );
                }
            } else {
                for id in broker.peer_publications(&domain)? {
                    print_peer_publication(&broker.peer_publication(&domain, &id)?);
                }
            }
        }
        Command::Peer(PeerCommand::DecidePublication {
            guild,
            domain,
            job_id,
            version,
            decision,
        }) => {
            let broker = open(&guild)?;
            let action = match decision {
                Decision::Confirm => PublicationDecision::Confirm,
                Decision::Reject => PublicationDecision::Reject,
                Decision::CloseCase => PublicationDecision::CloseCase,
            };
            broker.decide_peer_publication(&domain, &job_id, version, action)?;
            print_peer_publication(&broker.peer_publication(&domain, &job_id)?);
        }
        Command::Peer(PeerCommand::Sync { guild, domain }) => {
            let broker = Arc::new(open(&guild)?);
            let peer = PeerBroker::new(broker.config(), &domain)?;
            let end = tokio::runtime::Runtime::new()?
                .block_on(peer.sync_account(&broker))
                .map_err(|err| printable(&err.to_string()))?;
            println!(
                "{domain}  account={}  promised_by_peer={} NCU",
                end.number, end.total_ncu
            );
        }
        Command::Peer(PeerCommand::Account { guild, domain }) => {
            let config = GuildConfig::load(&guild.config)?;
            let out = io::BufWriter::new(io::stdout().lock());
            Broker::export_account(&config, &domain, out)?;
        }
        Command::Peer(PeerCommand::Check {
            guild,
            lease,
            worker,
        }) => {
            check_peer(&guild, &worker, &lease)?;
        }
        Command::Peer(PeerCommand::WriteOff { guild, domain, ncu }) => {
            let credit = open(&guild)?.write_off(&domain, ncu)?;
            println!("{domain}  written_off={} NCU", credit.written_off_ncu);
        }
        Command::Peer(PeerCommand::Cases { guild, domain }) => {
            print_cases(&domain, &open(&guild)?.peer_case_file(&domain)?);
        }
        Command::Peer(PeerCommand::CloseCase {
            guild,
            domain,
            handle,
        }) => {
            open(&guild)?.close_peer_case(&domain, &handle)?;
            println!("closed the case against {handle}@{domain}");
        }
        Command::Peer(PeerCommand::Jobs { guild, domain }) => {
            let config = GuildConfig::load(&guild.config)?;
            print_foreign_jobs(&PeerBroker::new(&config, &domain)?)?;
        }
        Command::Publication(PublicationCommand::List(guild)) => {
            open(&guild)?
                .claimed_publications()?
                .iter()
                .for_each(print_job);
        }
        Command::Publication(PublicationCommand::Confirm { guild, job_id }) => {
            print_job(&open(&guild)?.confirm_publication(&job_id, now)?);
        }
        Command::Publication(PublicationCommand::Reject { guild, job_id }) => {
            print_job(&open(&guild)?.reject_publication(&job_id)?);
        }
    }
    Ok(())
}

fn open(args: &GuildArgs) -> Result<Broker, Box<dyn Error>> {
    Ok(Broker::open(GuildConfig::load(&args.config)?)?)
}

fn check_peer(
    guild: &GuildArgs,
    worker: &std::path::Path,
    lease: &str,
) -> Result<(), Box<dyn Error>> {
    let config = GuildConfig::load(&guild.config)?;
    let check = PeerCheck::load(&config, lease).map_err(|err| printable(&err.to_string()))?;
    let proof = check.proof();
    let member = proof.delivery();
    let role = if member.scores.is_empty() {
        "text"
    } else {
        "score"
    };
    println!(
        "peer={} entry={} lease={} job={} shard={} delivery={role}",
        printable(check.peer()),
        check.number(),
        member.lease_id,
        member.job_id,
        member.shard_index
    );
    println!(
        "member={} output={}",
        printable(&member.worker.canonical_id()),
        member.output_sha256
    );
    println!(
        "Checking {} named completions out of {}. Scoring the entire shard.",
        proof.places().len(),
        proof.count()
    );
    let config = WorkerConfig::load(worker)?;
    let (runtime, review) = tokio::runtime::Runtime::new()?
        .block_on(check.run(&config))
        .map_err(|err| printable(&err.to_string()))?;
    println!("runtime={runtime}");
    println!("Places start at 0. Scores and ranks give temperature first and foreign second.");
    println!("Rank 1 is the highest in the shard. Ties share a rank.");
    for (i, comparison) in review.comparisons.iter().enumerate() {
        let local = comparison.local;
        println!(
            "place={} local=[{}, {}] rank=[{}, {}]",
            comparison.place,
            local.temperature,
            local.foreign,
            comparison.temperature_rank,
            comparison.foreign_rank,
        );
        let show = |who: &str, receipt: &hearth_core::ShardReceipt, agrees: bool| {
            let score = receipt.scores[i];
            let result = if agrees { "match" } else { "different" };
            println!(
                "  {who} {} [{}, {}] {result}",
                receipt.worker.canonical_id(),
                score.temperature,
                score.foreign,
            );
        };
        if let Some(agrees) = comparison.matches_delivery {
            show("submitted", member, agrees);
        }
        for (judge, &agrees) in proof.deciding().iter().zip(&comparison.matches) {
            show("deciding", judge, agrees);
        }
    }
    println!(
        "evidence sample={:.6} limit={:.6} whole={:.6} strongest_same_size={:.6}",
        review.sample_evidence,
        hearth_core::likelihood::evidence_limit(),
        review.whole_evidence,
        review.strongest_evidence,
    );
    println!("Only the named places count. Ranks cannot show whether the sample was random.");
    println!(
        "receipts_support_refutation={} local_refutation={} confirmed={}",
        review.supported,
        review.repeated,
        review.confirmed(),
    );
    if !review.confirmed() {
        return Err("the check did not confirm the verdict".into());
    }
    Ok(())
}

fn print_cases(holder: &str, file: &CaseFile) {
    println!("{holder}  open_cases={}", file.open_cases);
    for (handle, since) in &file.workers {
        println!("  open since {}: {handle}", since.format("%F %R"));
    }
    for verdict in &file.lost {
        println!(
            "  {}  job {} shard {}: {} {} {}{}",
            verdict.handed_in_at.format("%F %R"),
            verdict.job_id,
            verdict.shard_index,
            if verdict.is_undecided {
                "no verdict, but members contradict"
            } else {
                "others contradict"
            },
            if verdict.scored {
                "the score of"
            } else {
                "the result"
            },
            verdict.output_sha256,
            if verdict.worker_id == holder {
                String::new()
            } else {
                format!(" by {}", verdict.worker_id)
            },
        );
    }
    for (job_id, results) in &file.unaudited {
        println!("  job {job_id}: {results} results that were not audited");
    }
}

fn print_foreign_jobs(peer: &PeerBroker<'_>) -> Result<(), Box<dyn Error>> {
    tokio::runtime::Runtime::new()?.block_on(async {
        let jobs = peer.open_jobs().await;
        for status in jobs.map_err(|err| printable(&err.to_string()))? {
            let shards = status.shards;
            println!(
                "{}  open={}/{}",
                printable(&status.job_id),
                shards.open,
                shards.total
            );
            match peer.job(&status.job_id).await {
                Ok(job) => {
                    let ForeignJob {
                        requester,
                        manifest,
                        runtimes,
                        ..
                    } = job;
                    println!("  name     {}", printable(&manifest.metadata.name));
                    println!("  by       {}", printable(&requester.canonical_id()));
                    println!("  work     {}", manifest.workload.primitive);
                    println!("  price    {} per shard", manifest.scheduling.ncu_per_shard);
                    println!("  runtimes {}", runtimes.join(" "));
                }
                Err(err) => {
                    let reason = printable(&err.to_string());
                    // Asking for more makes no sense if the peer does not answer.
                    if err.ends_visit() {
                        return Err(reason.into());
                    }
                    println!("  refused  {reason}");
                }
            }
        }
        Ok(())
    })
}

fn print_peer_publication(job: &PeerPublication) {
    println!(
        "{}  state={:?}  version={}  first_delivery={}",
        printable(&job.job_id),
        job.state,
        job.version,
        job.first_at
    );
    if let Some(end) = job.deadline {
        println!("  deadline {end}");
    }
    if let Some(at) = job.reported_at {
        println!("  reported {at}");
    }
    if let Some(error) = &job.status_error {
        println!("  status request failed  {}", printable(error));
    }
    if let Some(problem) = &job.problem {
        println!("  problem  {}", printable(problem));
    }
}

fn print_job(job: &JobStatus) {
    println!("{}  {} by {}", job.job_id, job.name, job.requester_id);
    println!("  escrow   {:?}", job.escrow.status);
    println!("  target   {}", job.escrow.publish_target);
    if let Some(claim) = &job.escrow.claim {
        println!("  revision {}", claim.revision);
        println!("  path     {}", claim.path);
        println!("  sha256   {}", claim.sha256);
    }
    if let Some(problem) = &job.escrow.problem {
        println!("  problem  {problem}");
    }
}

fn run_broker(broker: Broker) -> Result<(), Box<dyn Error>> {
    tokio::runtime::Runtime::new()?.block_on(async {
        let listener = TcpListener::bind(broker.config().listen).await?;
        tracing::info!(
            guild = broker.config().domain,
            address = %listener.local_addr()?,
            "broker is listening"
        );
        serve(Arc::new(broker), listener, shutdown_signal()).await?;
        tracing::info!("broker stopped");
        Ok(())
    })
}

fn run_worker(worker: &Worker, drain: bool) -> Result<(), Box<dyn Error>> {
    tokio::runtime::Runtime::new()?.block_on(async {
        let shutdown = CancellationToken::new();
        let signal = shutdown.clone();
        tokio::spawn(async move {
            shutdown_signal().await;
            tracing::info!("stopping; the current shard goes back to the broker");
            signal.cancel();
        });
        Ok(worker.run(&shutdown, drain).await?)
    })
}

/// Completes on Ctrl-C or, on Unix, SIGTERM.
async fn shutdown_signal() {
    let interrupt = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                () = interrupt => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    interrupt.await;
}
