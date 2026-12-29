use super::provider::document;
use super::*;
use hearth_client::scoped::{
    ExecutionFile, PrivateDelivery, RecordedReturn, RegisteredExecution, Replay,
};
use hearth_client::{
    auth::sha256_hex,
    scoped::{LocalState, Provision},
};
use hearth_core::ShardOutput;
use hearth_core::SigningPayload;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Window {
    pub binding: String,
    pub proof: String,
    pub source: String,
    pub seen: i64,
    pub start: i64,
    pub end: i64,
    pub recorded: i64,
}

impl Record for Window {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/scoped/journal/window/v1")
            .field(&self.binding)
            .field(&self.proof)
            .field(&self.source)
            .field(self.seen.to_be_bytes())
            .field(self.start.to_be_bytes())
            .field(self.end.to_be_bytes())
            .field(self.recorded.to_be_bytes())
    }
}

impl Window {
    pub(super) fn record(
        binding: String,
        proof: &[u8],
        source: &[u8],
        s: &LocalState<'_>,
        recorded: i64,
    ) -> Self {
        Self {
            binding,
            proof: sha256_hex(proof),
            source: sha256_hex(source),
            seen: s.last_seen_ms,
            start: s.begins_ms,
            end: s.ends_ms,
            recorded,
        }
    }

    pub(super) fn snapshot<'a>(&self, p: &'a Provision, machine: &'a str) -> LocalState<'a> {
        let m = &p.machine.body;
        let h = &p.request.hold.body;
        LocalState {
            host: &m.host,
            active_machine: Some(machine),
            active_offer: &h.offer,
            last_seen_ms: self.seen,
            begins_ms: self.start,
            ends_ms: self.end,
            revision: m.revision,
            local_barrier: m.local_barrier,
            stop_revision: m.stop_revision,
            reservation: &h.reservation,
            epoch: h.epoch,
            memory_gib: h.memory_gib,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Source {
    pub registered: RegisteredExecution,
    pub original: RecordedReturn,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Preserved {
    pub window: Signed<Window>,
    pub source: Source,
}

impl Preserved {
    pub(super) fn read(bytes: &[u8]) -> Result<Self> {
        let value: Self = decode(bytes).map_err(|_| denied())?;
        if document(&value)? != bytes {
            return Err(denied());
        }
        Ok(value)
    }

    pub(super) fn verify(
        &self,
        r: &Replay<'_>,
        held: &super::provider::Reserved,
        capture: &PrivateDelivery,
        out: &ShardOutput,
        at: i64,
    ) -> Result<()> {
        let w = &self.window.body;
        let key = &r.selection().route.willing.body.writer.guild.key;
        if !self.window.authentic(key)
            || w.proof != sha256_hex(&document(capture)?)
            || w.binding != held.binding.body.reference()
            || w.recorded != at
            || w.source != sha256_hex(&document(&self.source)?)
        {
            return Err(denied());
        }
        let p = &held.provision;
        let tag = p.machine.body.reference();
        let prior = w.snapshot(p, &tag);
        let file = ExecutionFile {
            local: &prior,
            registered: &self.source.registered,
            provision: p,
            binding: &held.binding,
        };
        if !r.witnessing(&file, &self.source.original, capture, out, &[]) {
            return Err(denied());
        }
        Ok(())
    }
}
