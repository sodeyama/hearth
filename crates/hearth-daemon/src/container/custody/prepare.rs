use super::*;
use crate::container::{Container, ContainerOptions};
use tokio::process::Command;

impl LocalEngine {
    fn create_vllm(&self, binding: Binding, options: &ContainerOptions<'_>) -> io::Result<Command> {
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
        let mut confined = Container::confined(cmd, options, "60")?;
        confined.args(crate::vllm::DRIVER_ARGS);
        Ok(confined)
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
            "/runtime/driver.py"
        ]));
        assert!(args.windows(2).any(|v| v == ["--gpus", "device=0"]));
        assert!(
            !args
                .iter()
                .any(|v| ["--name", "--rm", "run", "start"].contains(v))
        );
    }
}
