use super::*;
use hearth_cli::setup::owner::proposal::Proposal;
use hearth_client::managed::Preview;
use hearth_core::models::LikelihoodEstimate;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Estimate {
    draft_id: String,
    template: String,
    devices: u32,
    items: u32,
    per_shard: u32,
    rollouts: u32,
    price: f64,
}

impl Estimate {
    fn quote(&self) -> Option<LikelihoodEstimate> {
        LikelihoodEstimate::all_shards(self.items, self.per_shard, self.rollouts, self.price)
    }

    pub(super) fn valid(&self) -> bool {
        is_lower_hex(&self.draft_id, 32)
            && is_lower_hex(&self.template, 32)
            && self.template != self.draft_id
            && (1..=32).contains(&self.devices)
            && self.quote().is_some()
    }

    pub(super) fn brief(&self) -> Request {
        Request::Prepare {
            template: self.template.clone(),
        }
    }

    pub(super) fn respond(&self, req: Request, reply: &mut Value) -> Result<(), Failure> {
        reply["mode"] = json!("managed_proposal");
        match req {
            Request::Capabilities {} => {
                reply["tools"] =
                    json!(["hearth_capabilities", "hearth_prepare", "hearth_get_draft"]);
                reply["template"] = json!(self.template);
                return Ok(());
            }
            Request::Prepare { template } if template == self.template => (),
            Request::Draft { draft_id } if draft_id == self.draft_id => (),
            _ => return Err(Failure::Unavailable),
        }
        let q = self.quote().ok_or(Failure::InvalidResponse)?;
        let fields = json!({
            "draft_id":self.draft_id,"state":"needs_owner","scope":"owner_devices",
            "submitted":false,"reserved":false,"posted_ncu":0,"managed_submission":false,
            "selected_devices":self.devices,"shards":q.shards,
            "required_slots":1,"max_parallel_slots":self.devices.min(q.shards),
            "generation_rollouts":u64::from(self.rollouts)*u64::from(self.items),
            "duration_seconds":null,"budget_ncu":null,"bond_ncu":null,
            "estimated_ncu":q.estimated_ncu,"generation_ncu":q.writing_ncu,
            "audit_ncu":q.audit_ncu,"scores_per_shard":2,"extra_scoring_possible":true,
            "next_action":"owner_review"
        });
        let Value::Object(fields) = fields else {
            return Err(Failure::InvalidResponse);
        };
        reply
            .as_object_mut()
            .ok_or(Failure::InvalidResponse)?
            .extend(fields);
        Ok(())
    }
}

pub(crate) fn handoff(proposal: &Proposal, p: &Preview, out: &Path) -> Result<(), Failure> {
    let estimate = Estimate {
        draft_id: proposal.id().into(),
        template: proposal.template_id().into(),
        devices: p.selected.len() as u32,
        items: p.workload.dataset_items,
        per_shard: p.shard_size,
        rollouts: p.rollouts_per_prompt,
        price: p.ncu_per_shard,
    };
    Snapshot::save(
        Content::Proposal { estimate },
        proposal.prepared(),
        proposal.expires(),
        out,
    )
}
