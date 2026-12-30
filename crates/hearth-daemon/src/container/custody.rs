use hearth_core::{SigningPayload, names::is_lower_hex};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io;

mod activity;
mod driver;
pub(crate) use driver::Attachment;
mod monitor;
mod prepare;
pub use monitor::{Monitor, Witness};
mod engine;
pub use engine::LocalEngine;
mod gpu;
pub use gpu::NvidiaGpu;
mod saved;
pub use saved::SavedExit;
mod terminal;
pub use terminal::Terminal;

#[cfg(test)]
mod tests;

type Hash = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    digest: Hash,
    gpu: Option<NvidiaGpu>,
}

impl Binding {
    pub fn new(pool: Hash, reservation: Hash, grant: Hash) -> Option<Self> {
        Self::build(None, pool, reservation, grant)
    }
    pub fn for_gpu(gpu: NvidiaGpu, pool: Hash, reservation: Hash, grant: Hash) -> Option<Self> {
        if gpu.pool() != pool {
            return None;
        }
        Self::build(Some(gpu), pool, reservation, grant)
    }
    fn build(gpu: Option<NvidiaGpu>, pool: Hash, reservation: Hash, grant: Hash) -> Option<Self> {
        if [pool, reservation, grant].contains(&[0; 32]) {
            return None;
        }
        let domain = if gpu.is_some() {
            "hearth/container/gpu-binding/v1"
        } else {
            "hearth/container/binding/v1"
        };
        let payload = SigningPayload::new(domain)
            .field(pool)
            .field(reservation)
            .field(grant);
        Some(Self {
            digest: Sha256::digest(payload.as_bytes()).into(),
            gpu,
        })
    }
    pub fn label(self) -> String {
        hex::encode(self.digest)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    id: Hash,
    binding: Binding,
    image: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Created,
    Running,
    Exited { code: u8, oom: bool },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Inspection {
    id: String,
    image: String,
    binding: String,
    devices: Option<gpu::Devices>,
    network: String,
    ipc: String,
    error: String,
    read_only: bool,
    privileged: bool,
    restart: String,
    restarts: u32,
    auto_remove: bool,
    status: String,
    running: bool,
    paused: bool,
    restarting: bool,
    dead: bool,
    pid: u32,
    code: i32,
    oom: bool,
    started: String,
    finished: String,
}

fn unknown() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "unconfirmed container identity or state",
    )
}

fn line(bytes: &[u8]) -> io::Result<&str> {
    let s = std::str::from_utf8(bytes).map_err(|_| unknown())?;
    let s = s.strip_suffix('\n').unwrap_or(s);
    if s.is_empty() || s.contains(['\n', '\r']) {
        return Err(unknown());
    }
    Ok(s)
}

fn time(s: &str) -> io::Result<i64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .and_then(|t| t.timestamp_nanos_opt())
        .ok_or_else(unknown)
}

impl Unit {
    pub fn created(binding: Binding, stdout: &[u8]) -> io::Result<Self> {
        if stdout.len() > 65 {
            return Err(unknown());
        }
        let id = line(stdout)?;
        if !is_lower_hex(id, 64) {
            return Err(unknown());
        }
        let mut bytes = [0; 32];
        hex::decode_to_slice(id, &mut bytes).map_err(|_| unknown())?;
        Self::recover(binding, bytes)
    }

    pub fn recover(binding: Binding, id: Hash) -> io::Result<Self> {
        if id == [0; 32] {
            return Err(unknown());
        }
        Ok(Self {
            id,
            binding,
            image: crate::vllm::IMAGE.to_owned(),
        })
    }

    pub fn fingerprint(&self) -> Hash {
        self.id
    }

    pub fn id(&self) -> String {
        hex::encode(self.id)
    }

    pub fn inspect(&self, stdout: &[u8]) -> io::Result<State> {
        self.observation(stdout).map(|(_, s)| s)
    }

    fn observation(&self, stdout: &[u8]) -> io::Result<(Inspection, State)> {
        if stdout.len() > 8192 {
            return Err(unknown());
        }
        let i: Inspection = serde_json::from_slice(stdout).map_err(|_| unknown())?;
        let status = self.state(&i)?;
        Ok((i, status))
    }

    fn state(&self, i: &Inspection) -> io::Result<State> {
        if i.id != self.id()
            || i.image != self.image
            || i.binding != self.binding.label()
            || self
                .binding
                .gpu
                .is_some_and(|gpu| !i.devices.as_ref().is_some_and(|devices| devices.only(gpu)))
            || i.network != "none"
            || i.ipc != "private"
            || !i.error.is_empty()
            || !i.read_only
            || i.privileged
            || i.auto_remove
            || i.restart != "no"
            || i.restarts != 0
            || i.dead
            || i.restarting
            || i.paused
        {
            return Err(unknown());
        }
        let never = "0001-01-01T00:00:00Z";
        match (i.status.as_str(), i.running, i.pid) {
            ("created", false, 0)
                if i.code == 0 && !i.oom && i.started == never && i.finished == never =>
            {
                Ok(State::Created)
            }
            ("running", true, 1..)
                if i.finished == never && i.code == 0 && !i.oom && time(&i.started)? > 0 =>
            {
                Ok(State::Running)
            }
            ("exited", false, 0)
                if time(&i.started)? > 0 && time(&i.finished)? >= time(&i.started)? =>
            {
                Ok(State::Exited {
                    code: i.code.try_into().map_err(|_| unknown())?,
                    oom: i.oom,
                })
            }
            _ => Err(unknown()),
        }
    }
}
