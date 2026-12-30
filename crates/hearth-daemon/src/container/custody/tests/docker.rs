use super::*;
mod attached;
mod watch;
use crate::container::{Container, ContainerOptions};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::time::sleep;

struct Lab {
    engine: LocalEngine,
    image: String,
    dir: tempfile::TempDir,
}

impl Lab {
    fn new() -> io::Result<Self> {
        let path = std::env::var_os("HEARTH_TEST_DOCKER_SOCKET").ok_or_else(unknown)?;
        let engine = LocalEngine::open(Path::new(&path))?;
        let image = std::env::var("HEARTH_TEST_DOCKER_IMAGE").map_err(|_| unknown())?;
        if !image
            .strip_prefix("sha256:")
            .is_some_and(|h| is_lower_hex(h, 64))
        {
            return Err(unknown());
        }
        let dir = tempfile::tempdir()?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        Ok(Self { engine, image, dir })
    }

    async fn prepare(&self, name: &str, control: bool) -> io::Result<Unit> {
        self.fixture(name, &["/usr/bin/sleep", if control { "7" } else { "24" }])
            .await
    }

    async fn fixture(&self, name: &str, args: &[&str]) -> io::Result<Unit> {
        self.bounded(name, args, "30").await
    }

    async fn bounded(&self, name: &str, args: &[&str], ceiling: &str) -> io::Result<Unit> {
        let random = || crate::random_id().map(|v| Sha256::digest(v).into());
        let binding = Binding::new(random()?, random()?, random()?).unwrap();
        eprintln!("private preparation {name} / {}", binding.label());
        let mut create = self.engine.command("create")?;
        create
            .args([
                "--pull",
                "never",
                "--interactive",
                "--restart",
                "no",
                "--name",
                name,
            ])
            .arg("--label")
            .arg(format!("org.hearth.binding={}", binding.label()));
        let options = ContainerOptions {
            image: &self.image,
            mounts: &[],
            environment: &[],
            memory_gb: 1,
            gpu: false,
        };
        let mut confined = Container::confined(create, &options, ceiling)?;
        let reply = self.engine.reply(confined.args(args)).await?;
        let mut unit = Unit::created(binding, &reply)?;
        unit.image = self.image.clone();
        eprintln!("private fixture {} / {}", unit.id(), unit.binding.label());
        assert_eq!(self.engine.state(&unit).await?, State::Created);
        assert!(self.engine.exit(&unit).await.is_err());
        Ok(unit)
    }

    async fn run(&self, unit: &Unit) -> io::Result<()> {
        assert_eq!(self.engine.state(unit).await?, State::Created);
        let id = unit.id();
        let reply = self
            .engine
            .reply(self.engine.command("start")?.arg(&id))
            .await?;
        assert_eq!(line(&reply)?, id);
        assert_eq!(self.engine.state(unit).await?, State::Running);
        Ok(())
    }

    async fn lose_client(&self, unit: &Unit) -> io::Result<()> {
        assert_eq!(self.engine.state(unit).await?, State::Created);
        let mut client = self
            .engine
            .command("start")?
            .args(["--attach", "--interactive", &unit.id()])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        for _ in 0..40 {
            if self.engine.state(unit).await? == State::Running {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(self.engine.state(unit).await?, State::Running);
        client.start_kill()?;
        let status = client.wait().await?;
        assert!(!status.success());
        assert_eq!(self.engine.state(unit).await?, State::Running);
        assert!(self.engine.exit(unit).await?.is_none());
        Ok(())
    }

    async fn finish(&self, unit: &Unit, record: Terminal) -> io::Result<()> {
        eprintln!(
            "private exit {} / {}",
            serde_json::to_string(&record)?,
            hex::encode(record.fingerprint())
        );
        let saved = unit.retain(self.dir.path(), record)?;
        self.engine.remove(unit, &saved).await?;
        saved.verify(unit)?;
        assert!(self.engine.exit(unit).await.is_err());
        assert!(self.engine.remove(unit, &saved).await.is_err());
        Ok(())
    }
}

#[tokio::test]
#[ignore = "requires a private local Docker engine and an installed CPU fixture image"]
async fn container_client_loss_and_name_reuse_do_not_release_or_retarget_work() -> io::Result<()> {
    let lab = Lab::new()?;
    let engine = &lab.engine;
    let name = format!("hearth-check-{}", crate::random_id()?);
    let target = lab.prepare(&name, false).await?;
    assert!(engine.interrupt(&target).await.is_err());
    engine
        .reply(
            engine
                .command("rename")?
                .args([target.id(), format!("{name}-first")]),
        )
        .await?;
    assert_eq!(engine.state(&target).await?, State::Created);
    let control = lab.prepare(&name, true).await?;
    assert_ne!(control.id(), target.id());
    lab.lose_client(&target).await?;
    lab.run(&control).await?;
    let mut wrong = target.clone();
    wrong.id = control.id;
    assert!(engine.interrupt(&wrong).await.is_err());
    assert!(engine.exit(&target).await?.is_none());
    let at = Instant::now();
    let stopped = engine.interrupt(&target).await?;
    eprintln!("matching interruption confirmed after {:?}", at.elapsed());
    assert_eq!(
        stopped.status(),
        State::Exited {
            code: 137,
            oom: false
        }
    );
    assert_eq!(engine.interrupt(&target).await?, stopped);
    lab.finish(&target, stopped).await?;
    assert_eq!(engine.state(&control).await?, State::Running);
    for _ in 0..45 {
        sleep(Duration::from_millis(250)).await;
        if let Some(exit) = engine.exit(&control).await? {
            assert_eq!(
                exit.status(),
                State::Exited {
                    code: 0,
                    oom: false
                }
            );
            return lab.finish(&control, exit).await;
        }
    }
    Err(unknown())
}
