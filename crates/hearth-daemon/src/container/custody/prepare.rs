use super::*;
use crate::container::{Container, ContainerOptions};
use tokio::process::Command;

pub(super) const FIXED_SECONDS: &str = "60";

impl LocalEngine {
    fn fixed_image(&self, binding: Binding, options: &ContainerOptions<'_>) -> io::Result<Command> {
        if !self.accepts(binding) {
            return Err(unknown());
        }
        let mut cmd = self.command("create")?;
        cmd.args([
            "--pull",
            "never",
            "--interactive",
            "--restart",
            "no",
            "--label",
        ])
        .arg(format!("org.hearth.binding={}", binding.label()));
        Container::confined_on(cmd, options, FIXED_SECONDS, binding.gpu)
    }
    fn create_vllm(&self, binding: Binding, options: &ContainerOptions<'_>) -> io::Result<Command> {
        let mut confined = self.fixed_image(binding, options)?;
        let (driver, settings) = crate::vllm::DRIVER_ARGS.split_last().ok_or_else(unknown)?;
        confined
            .args(settings)
            .args(["-c", crate::watchdog::deadline::DRIVER, driver]);
        Ok(confined)
    }

    #[cfg(test)]
    pub(crate) async fn prepare_probe(
        &self,
        binding: Binding,
        options: &ContainerOptions<'_>,
        phase: &str,
    ) -> io::Result<Unit> {
        if !matches!(phase, "load" | "generate" | "score") {
            return Err(unknown());
        }
        let args = crate::vllm::DRIVER_ARGS;
        let (driver, settings) = args.split_last().ok_or_else(unknown)?;
        let mut cmd = self.fixed_image(binding, options)?;
        cmd.args(settings)
            .arg("-c")
            .arg(format!(
                "{}\n{}",
                crate::watchdog::deadline::ARM,
                include_str!("phase.py")
            ))
            .args([phase, driver]);
        let id = self.reply(&mut cmd).await?;
        let unit = Unit::created(binding, &id)?;
        if self.state(&unit).await? != State::Created {
            return Err(unknown());
        }
        Ok(unit)
    }
    pub(crate) async fn prepare_vllm(
        &self,
        binding: Binding,
        options: &ContainerOptions<'_>,
    ) -> io::Result<Unit> {
        let reply = self.reply(&mut self.create_vllm(binding, options)?).await?;
        let unit = Unit::created(binding, &reply)?;
        if self.state(&unit).await? != State::Created {
            return Err(unknown());
        }
        Ok(unit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preparing_vllm_never_runs_or_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("test.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let engine = LocalEngine::open(&socket).unwrap();
        let binding = Binding::new([11; 32], [12; 32], [13; 32]).unwrap();
        let options = ContainerOptions {
            image: crate::vllm::IMAGE,
            mounts: &[(dir.path(), "/runtime"), (dir.path(), "/model")],
            environment: &[],
            gpu: true,
            memory_gb: 10,
        };
        let cmd = engine.create_vllm(binding, &options).unwrap();
        let args = cmd
            .as_std()
            .get_args()
            .map(|s| s.to_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            &args[2..10],
            [
                "container",
                "create",
                "--pull",
                "never",
                "--interactive",
                "--restart",
                "no",
                "--label"
            ]
        );
        assert_eq!(args[10], format!("org.hearth.binding={}", binding.label()));
        assert!(args.ends_with(&[
            crate::vllm::IMAGE,
            "--signal=KILL",
            "60",
            "python3",
            "-I",
            "-B",
            "-X",
            "utf8",
            "-c",
            crate::watchdog::deadline::DRIVER,
            "/runtime/driver.py"
        ]));
        assert!(args.windows(2).any(|v| v == ["--gpus", "device=0"]));
        let uuid = "GPU-00010203-0405-0607-0809-0a0b0c0d0e0f";
        let gpu = NvidiaGpu::from_inventory(uuid.as_bytes()).unwrap();
        let pin = Binding::for_gpu(gpu, gpu.pool(), [12; 32], [13; 32]).unwrap();
        assert!(engine.create_vllm(pin, &options).is_err());
        let local = LocalEngine::open_pinned(&socket, gpu.pool(), uuid.as_bytes()).unwrap();
        assert!(local.create_vllm(binding, &options).is_err());
        let pinned = local.create_vllm(pin, &options).unwrap();
        let flags = pinned.as_std().get_args().collect::<Vec<_>>();
        let targets = flags
            .windows(2)
            .filter(|v| v[0] == "--gpus")
            .map(|v| v[1].to_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(targets, [format!("device={uuid}")]);
        assert!(
            local
                .create_vllm(
                    pin,
                    &ContainerOptions {
                        gpu: false,
                        ..options
                    }
                )
                .is_err()
        );
        assert!(
            !args
                .iter()
                .any(|v| ["--name", "--rm", "run", "start"].contains(v))
        );
    }
}
