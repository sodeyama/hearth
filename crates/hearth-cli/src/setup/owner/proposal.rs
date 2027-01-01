use super::*;
use hearth_client::managed::{Inventory, Preview};
use hearth_core::{SigningPayload, names::is_lower_hex, verify_signature};
use serde::{Deserialize, Serialize};
use std::path::Path;

mod registry;
pub mod trial;
pub use registry::ReviewState;
#[cfg(test)]
mod tests;

pub const REVIEW_TTL: i64 = 900;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    body: Body,
    seal: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Body {
    draft_id: String,
    template_id: String,
    prepared: i64,
    expires: i64,
    template: String,
    inventory: String,
    selected: Vec<String>,
}

impl Body {
    fn payload(&self, route: &Route, inbox: &Path) -> Result<SigningPayload> {
        let base = inbox.canonicalize()?;
        Ok(SigningPayload::new("hearth/local-managed-proposal/v1")
            .field(&route.installation)
            .field(&route.name)
            .field(route.revision.to_be_bytes())
            .field(&route.url)
            .field(&route.pin)
            .field(&route.owner.public_key)
            .field(route.owner.canonical_id())
            .field(base.as_os_str().as_encoded_bytes())
            .field(store::encode(self)?))
    }

    fn terms(&self, route: &Route) -> Result<Preview> {
        if self.template.len() > 64 * 1024
            || self.inventory.len() > 64 * 1024
            || !is_lower_hex(&self.draft_id, 32)
            || !is_lower_hex(&self.template_id, 32)
            || self.draft_id == self.template_id
            || self.prepared <= 0
            || self.prepared.checked_add(REVIEW_TTL) != Some(self.expires)
            || !self.selected.windows(2).all(|p| p[0] < p[1])
        {
            return Err(Fault::Input("proposal"));
        }
        let inventory: Inventory = store::decode(&self.inventory)?;
        if inventory.owner.member != route.owner.canonical_id()
            || inventory.owner.key != route.owner.public_key
            || inventory.owner.guild.domain != route.owner.guild_domain
            || inventory.owner.guild.key != route.pin
            || inventory.observed_at_ms / 1000 > self.prepared
        {
            return Err(Fault::Unavailable);
        }
        inventory
            .preview(&self.template, &self.selected)
            .ok_or(Fault::Input("selection"))
    }
}

impl Proposal {
    pub fn prepare(
        route: &Route,
        inbox: &Path,
        template: String,
        inventory: String,
        mut selected: Vec<String>,
        now: i64,
    ) -> Result<(Self, Preview)> {
        selected.sort_unstable();
        let body = Body {
            draft_id: store::id()?,
            template_id: store::id()?,
            prepared: now,
            expires: now.checked_add(REVIEW_TTL).ok_or(Fault::Unavailable)?,
            template,
            inventory,
            selected,
        };
        let preview = body.terms(route)?;
        let credentials = Credentials::load(&route.identity).map_err(|_| Fault::Unavailable)?;
        if credentials.identity != route.owner {
            return Err(Fault::Unavailable);
        }
        let seal = credentials.key.sign(&body.payload(route, inbox)?);
        Ok((Self { body, seal }, preview))
    }

    pub fn inspect(&self, route: &Route, inbox: &Path, reference: &str) -> Result<Preview> {
        if reference != self.body.draft_id {
            return Err(Fault::Unavailable);
        }
        verify_signature(
            &route.owner.public_key,
            &self.body.payload(route, inbox)?,
            &self.seal,
        )
        .map_err(|_| Fault::Unavailable)?;
        self.body.terms(route)
    }

    pub fn id(&self) -> &str {
        &self.body.draft_id
    }
    pub fn template_id(&self) -> &str {
        &self.body.template_id
    }
    pub fn prepared(&self) -> i64 {
        self.body.prepared
    }
    pub fn expires(&self) -> i64 {
        self.body.expires
    }
    pub fn pending_at(&self, now: i64) -> bool {
        (self.prepared()..self.expires()).contains(&now)
    }
}
