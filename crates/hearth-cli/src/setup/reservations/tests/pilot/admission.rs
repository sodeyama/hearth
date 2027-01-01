use super::*;
use crate::setup::{
    owner::{
        Route,
        proposal::{
            Proposal, ReviewState,
            trial::{Approval, Tracked},
        },
    },
    private,
    store::{self, Store},
};
use hearth_client::managed::{
    Inventory,
    trial::{Admission, Support},
    view::{Inspect, Readout},
};
use std::{env, process};

mod entrance;

#[tokio::test]
async fn an_owner_recovers_one_admission_after_both_sides_restart() {
    admission(false, false).await;
}

#[tokio::test]
#[ignore = "set HEARTH_TEST_CLI to this checkout's hearth binary for both trial outcomes"]
async fn terminal_trial_decisions_use_the_persisted_receipt() {
    for refused in [false, true] {
        admission(true, refused).await;
    }
}

async fn admission(terminal: bool, refused: bool) {
    const INNER: &str = "HEARTH_TEST_ADMISSION_INNER";
    if env::var_os(INNER).is_none() {
        let home = tempdir().unwrap();
        let mut cmd = process::Command::new(env::current_exe().unwrap());
        cmd.env_clear()
            .env("HEARTH_HOME", home.path())
            .env(INNER, if refused { "refused" } else { "allowed" })
            .current_dir(home.path())
            .arg("--nocapture");
        if terminal {
            let exe = PathBuf::from(env::var_os("HEARTH_TEST_CLI").unwrap());
            assert!(exe.is_absolute() && exe.is_file());
            cmd.env("HEARTH_TEST_CLI", exe).args([
                "--ignored",
                "terminal_trial_decisions_use_the_persisted_receipt",
            ]);
        } else {
            cmd.arg("an_owner_recovers_one_admission_after_both_sides_restart");
        }
        let result = cmd.output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(home.path().join("verified").is_file());
        if terminal {
            for row in String::from_utf8_lossy(&result.stderr)
                .lines()
                .filter(|line| {
                    line.starts_with("review screen ") || line.starts_with("agent snapshot ")
                })
            {
                eprintln!("{row}");
            }
        }
        return;
    }
    if refused != (env::var(INNER).unwrap() == "refused") {
        return;
    }
    let root = env::current_dir().unwrap();
    assert_eq!(
        root,
        PathBuf::from(env::var_os("HEARTH_HOME").unwrap())
            .canonicalize()
            .unwrap()
    );
    assert!(root.read_dir().unwrap().next().is_none());
    let mut writers = vec![(MlxRuntime::reference(), 4); 3];
    if terminal {
        writers[1].0 = hearth_daemon::VllmRuntime::reference();
    }
    let lab = Pilot::stage(
        &writers,
        2,
        false,
        None,
        |body, path| {
            if terminal {
                comparison(body, path)
            } else {
                body
            }
        },
        false,
    )
    .await;
    let plan = &lab.plan;
    let owner = &plan.order.body.requester;
    terminal::desk(&root, &owner.guild.key, "http://127.0.0.1:9876");
    let route = Route::open("desk", None).unwrap().0;
    let observation = lab.home.managed_view(owner, &Inspect::Inventory).unwrap();
    let Readout::Inventory { devices } = observation.data else {
        panic!()
    };
    assert_eq!(devices.len(), 3);
    let inv = Inventory {
        version: 1,
        owner: owner.clone(),
        devices,
        salt: plan.salt.clone(),
        observed_at_ms: observation.observed_at_ms,
    };
    let chosen = plan
        .offers
        .iter()
        .map(|o| o.body.device.clone())
        .collect::<Vec<_>>();
    let scope = scope(owner, &chosen, &plan.salt).unwrap();
    let template = plan.manifest.replace(&scope, "@owner_devices@");
    let ids = chosen
        .iter()
        .rev()
        .map(|d| d.target.id.clone())
        .collect::<Vec<_>>();
    let inbox = root.join("inbox").join("managed-v1");
    let mut dirs = std::fs::DirBuilder::new();
    dirs.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dirs.mode(0o700);
    }
    dirs.create(&inbox).unwrap();
    let inventory = store::encode(&inv).unwrap();
    let draft = if terminal {
        entrance::seal(&root, &template, &inventory, &ids)
    } else {
        let (draft, _) =
            Proposal::prepare(&route, &inbox, template, inventory, ids, now() / 1000).unwrap();
        let retained = draft.retain(&route, &inbox).unwrap();
        private::create(
            &inbox.join(format!("managed-{}.json", retained.id())),
            &retained,
        )
        .unwrap();
        retained
    };
    let preview = draft.inspect(&route, &inbox, draft.id()).unwrap();
    assert_eq!(preview.job, plan.order.body.job);
    let render_for = |id: &str, label: &str| {
        if !terminal {
            return;
        }
        let output = process::Command::new(env::var_os("HEARTH_TEST_CLI").unwrap())
            .env_clear()
            .env("HEARTH_HOME", &root)
            .current_dir(&root)
            .args([
                "tui",
                "--profile",
                "desk",
                "--managed-review",
                id,
                "--inbox",
                "inbox",
                "--once",
            ])
            .output()
            .unwrap();
        if label == "unavailable" {
            assert!(!output.status.success() && output.stdout.is_empty());
            return;
        }
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        let mut lines = text.lines();
        let heading = lines.next().unwrap();
        let status = lines.next().unwrap();
        assert!(heading.ends_with(label), "{text}");
        if label == "Trial admitted" || label == "Trial refused" {
            assert!(text.contains("Earlier profile. Status only."));
        }
        if text.contains("Earlier profile. Status only.") {
            assert!(!text.contains("Review by") && !text.contains("Local owner seal checked."));
        }
        let expected = match label {
            "Owner review pending" => "Submission disabled.",
            "Trial awaiting receipt" => "Look up the original request.",
            "Trial admitted" => "Isolated queue only.",
            "Trial refused" => "Final decision.",
            _ => panic!(),
        };
        assert!(status.starts_with(expected), "{text}");
        eprintln!("review screen {heading} | {status}");
        if label.starts_with("Trial") {
            assert!(
                !text.contains("Owner review pending")
                    && !text.contains("No job or order signature")
            );
        }
    };
    let render = |label: &str| render_for(draft.id(), label);
    render("Owner review pending");
    let intent = draft.preview_trial(&route, &inbox, plan).unwrap();
    let expected = intent.reference();
    let data = lab._dir.path().join("home");
    let pin = create_missing_broker_key(&data).unwrap();
    let support = [pin, key(11), key(12)]
        .iter()
        .map(|k| Support::attest(&intent, plan, k, now()).unwrap())
        .collect::<Vec<_>>();
    let approve = |evidence| {
        Approval {
            proposal: &draft,
            route: &route,
            inbox: &inbox,
            plan: plan.clone(),
            intent: intent.clone(),
            support: evidence,
            confirmation: &expected,
        }
        .commit()
    };
    assert!(approve(support[..2].to_vec()).is_err());
    assert_eq!(draft.state(&route, &inbox).unwrap(), ReviewState::Pending);
    let ready = std::sync::Barrier::new(2);
    let sign = || {
        ready.wait();
        approve(support.clone())
    };
    let (left, right) = std::thread::scope(|scope| {
        let task = scope.spawn(sign);
        let other = sign();
        (task.join().unwrap(), other)
    });
    assert_ne!(left.is_ok(), right.is_ok());
    let original = left.or(right).unwrap();
    let bytes = original.verified_bytes().unwrap();
    assert_eq!(
        draft.state(&route, &inbox).unwrap(),
        ReviewState::TrialRecorded
    );
    assert!(draft.decline(&route, &inbox).is_err());
    assert!(approve(support).is_err());
    let open = || Store::open(&store::home().unwrap(), false).unwrap();
    let tracked = Tracked {
        draft: draft.id(),
        route: &route,
    };
    let missing = tracked.lookup(&mut open()).unwrap();
    let absence = lab.home.lookup_trial(&missing).unwrap();
    assert!(
        tracked
            .resolve(&mut open(), &missing, &absence)
            .unwrap()
            .is_none()
    );
    render("Trial awaiting receipt");
    if refused {
        lab.home
            .withdraw_permission(&lab.nodes[0].consent.host, &plan.offers[0].body.reference())
            .unwrap();
    }
    let receipt = lab
        .home
        .admit_trial(&Admission::decode(&bytes).unwrap())
        .unwrap();
    assert_eq!(receipt.body.admitted, !refused);
    assert!(receipt.matches(&original));
    render("Trial awaiting receipt");
    assert!(tracked.receipt(&mut open()).unwrap().is_none());
    let change = |field: &str, value: serde_json::Value| {
        let db = open();
        let (revision, mut p) = store::load(&db.conn, "desk", None).unwrap();
        p.settings.insert(field.into(), value);
        p.validate().unwrap();
        assert_eq!(
            db.conn
                .execute(
                    "INSERT INTO revisions(name,revision,body) VALUES('desk',?1,?2)",
                    rusqlite::params![revision + 1, store::encode(&p).unwrap()]
                )
                .unwrap(),
            1
        );
    };
    change("console.refresh_secs", serde_json::json!(9));
    assert!(draft.state(&route, &inbox).is_err());
    let newer = Route::open("desk", None).unwrap().0;
    let prior = Tracked {
        draft: draft.id(),
        route: &newer,
    };
    assert_eq!(
        prior.previous_state(&draft, &inbox).unwrap(),
        ReviewState::TrialRecorded
    );
    assert!(prior.previous_state(&draft, &root).is_err());
    assert!(draft.decline(&newer, &inbox).is_err());
    render("Trial awaiting receipt");
    drop(lab.home);

    let mut cfg: GuildConfig =
        toml::from_str("domain='home.example'\ndata_dir='.'\napproved_runtimes=[]").unwrap();
    cfg.approved_runtimes = writers[..2].iter().map(|(r, _)| r.clone()).collect();
    cfg.approved_runtimes.sort();
    cfg.approved_runtimes.dedup();
    cfg.data_dir = data;
    let broker = Broker::open(cfg).unwrap().with_device_control().unwrap();
    let resumed = Route::open("desk", None).unwrap().0;
    let tracked = Tracked {
        draft: draft.id(),
        route: &resumed,
    };
    let query = tracked.lookup(&mut open()).unwrap();
    assert!(tracked.resolve(&mut open(), &query, &absence).is_err());
    let answer = broker.lookup_trial(&query).unwrap();
    assert_eq!(
        tracked.resolve(&mut open(), &query, &answer).unwrap(),
        Some(receipt.clone())
    );
    assert_eq!(tracked.receipt(&mut open()).unwrap(), Some(receipt.clone()));
    assert!(tracked.lookup(&mut open()).is_err());
    assert!(draft.preview_trial(&resumed, &inbox, plan).is_err());
    assert_eq!(broker.admit_trial(&original).unwrap(), receipt);
    assert_eq!(
        tracked.resolve(&mut open(), &missing, &absence).unwrap(),
        Some(receipt.clone())
    );
    let expected = if refused {
        ReviewState::TrialRefused
    } else {
        ReviewState::TrialAdmitted
    };
    assert_eq!(tracked.previous_state(&draft, &inbox).unwrap(), expected);
    let other_id = store::id().unwrap();
    assert_ne!(other_id, draft.id());
    private::create(&inbox.join(format!("managed-{other_id}.json")), &draft).unwrap();
    render_for(&other_id, "unavailable");
    render(if refused {
        "Trial refused"
    } else {
        "Trial admitted"
    });
    change(
        "console.broker_key",
        serde_json::json!(key(99).public_key()),
    );
    let moved = Route::open("desk", None).unwrap().0;
    let other = Tracked {
        draft: draft.id(),
        route: &moved,
    };
    assert!(other.previous_state(&draft, &inbox).is_err());
    render("unavailable");
    if refused {
        assert!(broker.owner_plan(owner, &intent.order).is_err());
        std::fs::write(root.join("verified"), b"OK").unwrap();
        return;
    }

    assert_eq!(&broker.owner_plan(owner, &intent.order).unwrap(), plan);
    let observed = broker
        .managed_view(
            owner,
            &Inspect::Status {
                job: preview.job,
                from: 0,
            },
        )
        .unwrap();
    let Readout::Status { page } = observed.data else {
        panic!()
    };
    assert_eq!(page.counts.open, 4);
    assert_eq!(page.counts.held, 0);
    if terminal {
        let pilot = Pilot {
            home: Arc::new(broker),
            ..lab
        };
        super::intents::distribution::observe_admitted(
            pilot,
            original,
            receipt,
            entrance::progress,
        )
        .await;
    }
    std::fs::write(root.join("verified"), b"OK").unwrap();
}
