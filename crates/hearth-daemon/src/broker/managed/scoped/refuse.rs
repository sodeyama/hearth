use super::*;
use hearth_client::scoped::{Refusal, Willing};

impl Broker {
    pub fn refuse_scoped(&self, consent: &Signed<Willing>, end: &Signed<Refusal>) -> Result<bool> {
        self.refuse_scoped_at(consent, end, || Utc::now().timestamp_millis())
    }

    pub(in crate::broker::managed) fn refuse_scoped_at(
        &self,
        consent: &Signed<Willing>,
        end: &Signed<Refusal>,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        self.transact(|db| {
            let now = clock();
            let w = &consent.body;
            let issuer = [&w.requester.guild, &w.writer.guild]
                .into_iter()
                .find(|u| u.domain == self.config.domain)
                .ok_or_else(denied)?;
            self.check_operator(db, issuer)?;
            if !end.ends(consent, now) {
                return Err(denied());
            }
            let r = &end.body;
            let bytes = serde_json::to_vec(end).map_err(|_| denied())?;
            let prior = db
                .query_row(
                    "SELECT proof FROM scoped_refusals WHERE willingness=?1 AND signer=?2",
                    params![r.willingness, r.signer],
                    |q| q.get::<_, Vec<u8>>(0),
                )
                .optional()?;
            if let Some(old) = prior {
                if bytes == old {
                    return Ok(false);
                }
                return Err(denied());
            }
            db.execute(
                "INSERT INTO scoped_refusals(willingness,signer,proof,recorded_ms)
                VALUES(?1,?2,?3,?4)",
                params![r.willingness, r.signer, bytes, now],
            )?;
            Ok(true)
        })
    }
}
