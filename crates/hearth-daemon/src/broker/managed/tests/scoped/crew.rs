mod gate;
use super::*;
use hearth_client::{document::read, invitation::Transcript};
use serde_json::Value;
use std::{path::PathBuf, process::Command};

pub(super) struct Crew {
    pub lab: Lab,
    pub author: u8,
    pub writer: u8,
    pub auditor: u8,
    pub observer: u8,
    pub device: u8,
}

impl Crew {
    pub(super) fn new(reverse: bool) -> Self {
        Self::with_runtime(reverse, crate::MlxRuntime::reference())
    }

    pub(super) fn with_runtime(reverse: bool, runtime: String) -> Self {
        let (domain, author, writer, auditor, observer, device) = if reverse {
            ("west.example", 12, 41, 61, 72, 9)
        } else {
            ("east.example", 11, 31, 51, 71, 1)
        };
        let dir = tempfile::tempdir().unwrap();
        let mut config: GuildConfig =
            toml::from_str("domain='home.example'\ndata_dir='.'\napproved_runtimes=[]").unwrap();
        config.domain = domain.into();
        config.data_dir = dir.path().join("data");
        config.approved_runtimes = vec![runtime];
        crate::create_guild_dir(&config.data_dir).unwrap();
        let keypair = create_missing_broker_key(&config.data_dir).unwrap();
        std::fs::write(
            dir.path().join("guild.toml"),
            toml::to_string(&config).unwrap(),
        )
        .unwrap();
        let broker = Broker::open(config).unwrap().with_device_control().unwrap();
        broker.serving_audience().unwrap();
        let owner = Account {
            member: format!("github:member{author}@{domain}"),
            key: key(author).public_key(),
            guild: Guild {
                domain: domain.into(),
                key: keypair.public_key(),
            },
        };
        let crew = Self {
            lab: Lab {
                broker,
                owner,
                _dir: dir,
            },
            author,
            writer,
            auditor,
            observer,
            device,
        };
        crew.join(author);
        crew
    }
    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.lab._dir.path().join(name)
    }

    fn call(&self, program: &str, args: &[&str], ok: bool) -> String {
        let root =
            PathBuf::from(std::env::var_os("HEARTH_BIN_DIR").expect("matching test binaries"));
        assert!(root.is_absolute());
        let result = Command::new(root.join(program))
            .current_dir(self.lab._dir.path())
            .env_clear()
            .env("HOME", self.lab._dir.path())
            .env("HEARTH_HOME", self.path("cli"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            result.status.success(),
            ok,
            "{program} {} {}",
            args[0],
            args[1]
        );
        String::from_utf8(result.stdout).unwrap()
    }

    pub(super) fn request(&self, program: &str, args: &[&str]) -> Value {
        serde_json::from_str(&self.call(program, args, true)).unwrap()
    }

    pub(super) fn join(&self, n: u8) {
        let handle = format!("github:member{n}");
        let me = &self.lab.owner.guild;
        let identity = format!("{n}.key");
        let plan = format!("{n}.plan");
        let app = format!("{n}.application");
        let decision = format!("{n}.decision");
        let retry = format!("{n}.retry");
        Credentials::new(&handle, &me.domain, key(n))
            .create(&self.path(&identity))
            .unwrap();
        let review = self.request(
            "hearth",
            &[
                "join",
                "plan",
                "--identity",
                &identity,
                "--broker-key",
                &me.key,
                "--no-partners",
                "--out",
                &plan,
                "--json",
            ],
        );
        let tag = review["reference"].as_str().unwrap();
        self.call(
            "hearth",
            &[
                "join",
                "sign",
                "--identity",
                &identity,
                "--broker-key",
                &me.key,
                "--plan",
                &plan,
                "--out",
                &app,
                "--approve",
                tag,
            ],
            true,
        );
        let file = self.request(
            "hearthd",
            &[
                "member",
                "review",
                "--config",
                "guild.toml",
                "--application",
                &app,
            ],
        );
        assert_eq!(file["reference"], tag);
        assert_eq!(file["audience_matches"], true);
        for out in [&decision, &retry] {
            self.call(
                "hearthd",
                &[
                    "member",
                    "decide",
                    "--config",
                    "guild.toml",
                    "--application",
                    &app,
                    "--confirm",
                    tag,
                    "--verified-handle",
                    &handle,
                    "--out",
                    out,
                ],
                true,
            );
        }
        assert_eq!(
            std::fs::read(self.path(&decision)).unwrap(),
            std::fs::read(self.path(&retry)).unwrap()
        );
    }

    pub(super) fn partner(&self, peer: &Self) -> Transcript {
        let a = &self.lab.owner.guild;
        let b = &peer.lab.owner.guild;
        let invite = self.request(
            "hearthd",
            &[
                "invite",
                "propose",
                "--config",
                "guild.toml",
                "--origin",
                &format!("https://{}/", a.domain),
                "--peer",
                &b.domain,
                "--peer-key",
                &b.key,
                "--peer-origin",
                &format!("https://{}/", b.domain),
                "--out",
                "invite",
                "--json",
            ],
        );
        let tag = invite["reference"].as_str().unwrap();
        let mut message = self.path("invite");
        for (local, other, step, phase) in [
            (self, b, "approve", "pending"),
            (peer, a, "approve", "agreed"),
            (self, b, "exchange", "active"),
            (peer, a, "exchange", "active"),
        ] {
            let value = local.request(
                "hearthd",
                &[
                    "invite",
                    step,
                    "--config",
                    "guild.toml",
                    "--document",
                    message.to_str().unwrap(),
                    "--peer-key",
                    &other.key,
                    "--confirm",
                    tag,
                    "--out",
                    step,
                    "--json",
                ],
            );
            assert_eq!(value["phase"], phase);
            assert_eq!(value["work_access"], false);
            message = local.path(step);
        }
        let screen = self.call(
            "hearth",
            &[
                "tui",
                "--invitation",
                message.to_str().unwrap(),
                "--guild",
                &a.domain,
                "--broker-key",
                &a.key,
                "--peer-key",
                &b.key,
                "--once",
            ],
            true,
        );
        assert!(screen.contains("Active") && screen.contains("No job, GPU or credit access"));
        let doc: Transcript = read(&message).unwrap();
        let id = &doc.invitation.body.id;
        assert_eq!(peer.lab.broker.introduction(id).unwrap(), doc);
        doc
    }

    pub(super) fn team(&self) {
        for i in [
            self.writer,
            self.writer + 1,
            self.auditor,
            self.auditor + 1,
            self.auditor + 2,
            self.observer,
        ] {
            self.join(i);
        }
    }
}

#[test]
#[ignore = "requires matching CLI and daemon binaries"]
fn signed_cross_guild_roster_and_tui_with_disposable_identities() {
    let a = Crew::new(false);
    let b = Crew::new(true);
    assert_ne!(a.lab.owner.key, b.lab.owner.key);
    assert_ne!(a.author, b.author);
    assert_ne!(a.device, b.device);
    a.team();
    b.team();
    let _doc = a.partner(&b);
    for x in [&a, &b] {
        x.lab
            .broker
            .transact(|db| {
                let n: (u32, u32, u32) = db.query_row(
                    "SELECT
                (SELECT COUNT(*) FROM member_decisions),(SELECT COUNT(*) FROM members),
                (SELECT COUNT(*) FROM scoped_choices)",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                assert_eq!(n, (7, 7, 0));
                Ok(())
            })
            .unwrap();
    }
}
