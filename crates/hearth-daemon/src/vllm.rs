//! The runtime for NVIDIA GPUs: vLLM in a container (RFC-0007).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use hearth_core::SigningPayload;
use sha2::{Digest, Sha256};

use crate::container::{Container, ContainerOptions};
use crate::text::{DRIVER, Driver, TextRuntime};

mod fixed;
pub(crate) const DRIVER_ARGS: &[&str] =
    &["python3", "-I", "-B", "-X", "utf8", "/runtime/driver.py"];

/// `vllm/vllm-openai:v0.35.0`, for x86-64 and Arm.
pub(crate) const IMAGE: &str = "docker.io/vllm/vllm-openai@sha256:626d4b152473e627bf5e90e91e4e37a654e9e3701c27926e89acec55a6cc3c56";
const BACKEND: &str = include_str!("../runtimes/vllm/backend.py");
const ENVIRONMENT: &[(&str, &str)] = &[
    ("HOME", "/tmp"),
    ("HF_HUB_OFFLINE", "1"),
    // `transformers` would like to download code to run on the GPU.
    ("USE_HUB_KERNELS", "NO"),
    ("VLLM_NO_USAGE_STATS", "1"),
    // One process, so that the order of the work does not depend on timing.
    ("VLLM_ENABLE_V1_MULTIPROCESSING", "0"),
];
/// Written last, so an interrupted installation is not mistaken for a runtime.
const MARKER: &str = "installed";
/// What the runtime needs in addition to the model and its cache.
const EXTRA_MEMORY_GB: u32 = 8;

/// The `vllm` runtime that this build of `hearthd` defines.
#[derive(Debug, Clone)]
pub struct VllmRuntime {
    dir: PathBuf,
    vram_gb: u32,
}

impl VllmRuntime {
    /// The runtime as installed below a worker's data directory, for models that
    /// take up to `vram_gb`.
    #[must_use]
    pub fn new(data_dir: &Path, vram_gb: u32) -> Self {
        let name = format!("vllm-{}", &definition_digest()[..16]);
        Self {
            dir: data_dir.join("runtimes").join(name),
            vram_gb,
        }
    }

    /// Reference for manifests and allowlists. The digest covers everything
    /// that decides what the runtime computes.
    #[must_use]
    pub fn reference() -> String {
        format!("hearth/vllm@sha256:{}", definition_digest())
    }

    /// Whether the driver and the image are on this machine.
    #[must_use]
    pub fn is_installed(&self) -> bool {
        self.dir.join(MARKER).is_file()
            && Command::new("docker")
                .args(["image", "inspect", IMAGE])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
    }

    /// Download the image with `docker`, which checks it against its digest.
    pub fn install(&self) -> io::Result<()> {
        let status = Command::new("docker")
            .args(["pull", IMAGE])
            .status()
            .map_err(|err| io::Error::new(err.kind(), format!("cannot start docker: {err}")))?;
        if !status.success() {
            return Err(io::Error::other(format!("docker failed with {status}")));
        }
        fs::create_dir_all(&self.dir)?;
        fs::write(self.dir.join("driver.py"), DRIVER)?;
        fs::write(self.dir.join("backend.py"), BACKEND)?;
        fs::write(self.dir.join(MARKER), "")
    }
}

fn definition_digest() -> String {
    let mut payload = SigningPayload::new("hearth/runtime/vllm/v1")
        .field(IMAGE)
        .field(DRIVER)
        .field(BACKEND);
    for (name, value) in ENVIRONMENT {
        payload = payload.field(name).field(value);
    }
    hex::encode(Sha256::digest(payload.as_bytes()))
}

impl TextRuntime for VllmRuntime {
    fn start(&self, model: &Path) -> io::Result<Driver> {
        let container = Container::create()?;
        let child = container
            .command(&ContainerOptions {
                image: IMAGE,
                mounts: &[(&self.dir, "/runtime"), (model, "/model")],
                environment: ENVIRONMENT,
                memory_gb: self.vram_gb.saturating_add(EXTRA_MEMORY_GB),
                gpu: true,
            })?
            .args(DRIVER_ARGS)
            .spawn()?;
        Ok(Driver {
            child,
            model: "/model".into(),
            _confinement: Box::new(container),
        })
    }
}
