use super::*;
use hearth_client::{document::Record, managed::Host};
use hearth_daemon::Broker;

#[must_use]
pub struct DeliveryRetry {
    pub stop: Result<Option<bool>>,
    pub writing: Result<Option<Signed<Accepted>>>,
}

impl Book {
    pub async fn retry_delivery(
        &mut self,
        gate: &impl Enforcer,
        home: &Broker,
        host: &Host,
        grant: &str,
    ) -> DeliveryRetry {
        let stop = self.forward_stop(gate, home, host);
        let writing = self.retry_writing(gate, home, host, grant).await;
        DeliveryRetry { stop, writing }
    }

    async fn retry_writing(
        &mut self,
        gate: &impl Enforcer,
        home: &Broker,
        host: &Host,
        grant: &str,
    ) -> Result<Option<Signed<Accepted>>> {
        self.same_authority(gate)?;
        let Some(pending) = self.pending_writing(grant)? else {
            return Ok(None);
        };
        if pending.context.policy.host != *host {
            return Err(Fault::Conflict);
        }
        let plan = &pending.context.plan;
        let pinned = home
            .owner_plan(&host.owner, &plan.order.body.reference())
            .map_err(|_| Fault::Unavailable)?;
        if pinned != *plan {
            return Err(Fault::Conflict);
        }
        self.same_authority(gate)?;
        let receipt = home
            .accept_writing(&pending.proof, &pending.output)
            .await
            .map_err(|_| Fault::Unavailable)?;
        self.same_authority(gate)?;
        self.acknowledge(&pending, &receipt)?;
        Ok(Some(receipt))
    }
}
