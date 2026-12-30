use super::*;
use std::{
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};

const FORMAT: &str = concat!(
    r#"{"id":{{json .Id}},"image":{{json .Config.Image}},"#,
    r#""binding":{{json (index .Config.Labels "org.hearth.binding")}},"#,
    r#""devices":{"requests":{{json .HostConfig.DeviceRequests}},"#,
    r#""direct":{{json .HostConfig.Devices}},"rules":{{json .HostConfig.DeviceCgroupRules}}},"#,
    r#""network":{{json .HostConfig.NetworkMode}},"ipc":{{json .HostConfig.IpcMode}},"#,
    r#""read_only":{{json .HostConfig.ReadonlyRootfs}},"privileged":{{json .HostConfig.Privileged}},"#,
    r#""auto_remove":{{json .HostConfig.AutoRemove}},"restart":{{json .HostConfig.RestartPolicy.Name}},"#,
    r#""restarts":{{json .RestartCount}},"status":{{json .State.Status}},"error":{{json .State.Error}},"#,
    r#""running":{{json .State.Running}},"paused":{{json .State.Paused}},"restarting":{{json .State.Restarting}},"#,
    r#""dead":{{json .State.Dead}},"pid":{{json .State.Pid}},"code":{{json .State.ExitCode}},"#,
    r#""oom":{{json .State.OOMKilled}},"started":{{json .State.StartedAt}},"finished":{{json .State.FinishedAt}}}"#
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalEngine {
    path: PathBuf,
    host: String,
    node: (u64, u64),
    gpu: Option<NvidiaGpu>,
}

impl LocalEngine {
    pub fn open(socket: &Path) -> io::Result<Self> {
        if !socket.is_absolute() {
            return Err(unknown());
        }
        let path = socket.canonicalize()?;
        let name = path
            .to_str()
            .filter(|s| !s.contains(['%', '?', '#', ':']) && !s.chars().any(char::is_control))
            .ok_or_else(unknown)?;
        let host = format!("unix://{name}");
        let node = Self::identity(&path)?;
        Ok(Self {
            path,
            host,
            node,
            gpu: None,
        })
    }

    pub fn open_pinned(socket: &Path, pool: Hash, inventory: &[u8]) -> io::Result<Self> {
        let gpu = NvidiaGpu::from_inventory(inventory)
            .filter(|gpu| gpu.pool() == pool)
            .ok_or_else(unknown)?;
        let mut engine = Self::open(socket)?;
        engine.gpu = Some(gpu);
        Ok(engine)
    }

    pub(super) fn accepts(&self, binding: Binding) -> bool {
        self.gpu == binding.gpu
    }

    pub(crate) fn gpu_for(&self, pool: &str) -> io::Result<NvidiaGpu> {
        self.gpu
            .filter(|gpu| hex::encode(gpu.pool()) == pool)
            .ok_or_else(unknown)
    }

    fn identity(path: &Path) -> io::Result<(u64, u64)> {
        let meta = path.symlink_metadata()?;
        if !meta.file_type().is_socket() {
            return Err(unknown());
        }
        Ok((meta.dev(), meta.ino()))
    }

    fn check(&self) -> io::Result<()> {
        if Self::identity(&self.path)? == self.node {
            Ok(())
        } else {
            Err(unknown())
        }
    }

    pub(super) fn command(&self, action: &str) -> io::Result<Command> {
        self.check()?;
        let mut c = Command::new(super::super::DOCKER);
        for var in [
            "DOCKER_CONTEXT",
            "DOCKER_HOST",
            "DOCKER_TLS",
            "DOCKER_TLS_VERIFY",
            "DOCKER_CERT_PATH",
            "DOCKER_API_VERSION",
        ] {
            c.env_remove(var);
        }
        c.args(["--host", &self.host, "container", action])
            .process_group(0)
            .kill_on_drop(true);
        Ok(c)
    }

    pub(super) async fn reply(&self, command: &mut Command) -> io::Result<Vec<u8>> {
        self.check()?;
        let result = timeout(Duration::from_secs(4), async {
            let mut child = command
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()?;
            let mut out = Vec::new();
            child
                .stdout
                .take()
                .ok_or_else(unknown)?
                .take(8193)
                .read_to_end(&mut out)
                .await?;
            if out.len() > 8192 || !child.wait().await?.success() {
                return Err(unknown());
            }
            Ok(out)
        })
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
        self.check()?;
        Ok(result)
    }

    async fn snapshot(&self, unit: &Unit) -> io::Result<Vec<u8>> {
        if !self.accepts(unit.binding) {
            return Err(unknown());
        }
        self.reply(
            self.command("inspect")?
                .args(["--format", FORMAT, &unit.id()]),
        )
        .await
    }

    pub async fn state(&self, unit: &Unit) -> io::Result<State> {
        unit.inspect(&self.snapshot(unit).await?)
    }

    pub async fn exit(&self, unit: &Unit) -> io::Result<Option<Terminal>> {
        let before = self.snapshot(unit).await?;
        match unit.inspect(&before)? {
            State::Created => return Err(unknown()),
            State::Running => return Ok(None),
            State::Exited { .. } => {}
        }
        let reply = self.reply(self.command("wait")?.arg(unit.id())).await?;
        let after = self.snapshot(unit).await?;
        unit.corroborate(&before, &reply, &after).map(Some)
    }

    pub async fn interrupt(&self, unit: &Unit) -> io::Result<Terminal> {
        match self.state(unit).await? {
            State::Created => return Err(unknown()),
            State::Running => {
                let id = unit.id();
                let reply = self
                    .reply(self.command("kill")?.args(["--signal=KILL", &id]))
                    .await?;
                if line(&reply)? != id {
                    return Err(unknown());
                }
            }
            State::Exited { .. } => {}
        }
        self.exit(unit).await?.ok_or_else(unknown)
    }

    pub async fn remove(&self, unit: &Unit, saved: &SavedExit) -> io::Result<()> {
        let record = saved.record();
        saved.verify(unit)?;
        if self.exit(unit).await?.as_ref() != Some(record) {
            return Err(unknown());
        }
        saved.verify(unit)?;
        let ack = self.reply(self.command("rm")?.arg(unit.id())).await?;
        record.check_removal(unit, &ack)
    }
}
