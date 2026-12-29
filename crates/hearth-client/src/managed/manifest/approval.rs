use super::{
    roster::{Review, ScopeDraft},
    *,
};
use crate::{Credentials, document::LIMIT};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ScopeApproval {
    pub version: u32,
    pub review: Signed<Review>,
    pub manifest_signature: String,
}

#[derive(Debug, Clone)]
pub struct ScopedJob {
    draft: ScopeDraft,
}

impl ScopeApproval {
    pub fn approve(
        raw: &str,
        author: &Credentials,
        broker_key: &str,
        confirm: &str,
    ) -> Option<Self> {
        let user = &author.identity;
        if user.public_key != author.key.public_key() {
            return None;
        }
        let requester = Account {
            guild: Guild {
                domain: user.guild_domain.clone(),
                key: broker_key.to_owned(),
            },
            member: user.canonical_id(),
            key: user.public_key.clone(),
        };
        let draft = ScopeDraft::preview(raw, &requester)?;
        if !digest(confirm) || draft.review.reference() != confirm {
            return None;
        }
        let doc = Self {
            version: 1,
            review: draft.review.sign(&author.key).ok()?,
            manifest_signature: author
                .key
                .sign(&manifest_payload(&requester.guild.domain, raw)),
        };
        doc.verify(raw, &requester)?;
        Some(doc)
    }

    pub fn verify(&self, raw: &str, expected: &Account) -> Option<ScopedJob> {
        if self.version != 1
            || !expected.valid()
            || &self.review.body.requester != expected
            || raw.len() > 65536
            || serde_json::to_vec(self).ok()?.len() > LIMIT
            || !self.review.authentic(&expected.key)
        {
            return None;
        }
        verify_signature(
            &expected.key,
            &manifest_payload(&expected.guild.domain, raw),
            &self.manifest_signature,
        )
        .ok()?;
        let draft = ScopeDraft::preview(raw, expected)?;
        (draft.review == self.review.body).then_some(ScopedJob { draft })
    }
}

impl ScopedJob {
    pub fn draft(&self) -> &ScopeDraft {
        &self.draft
    }
    pub fn id(&self) -> &str {
        &self.draft.review.job
    }
}
