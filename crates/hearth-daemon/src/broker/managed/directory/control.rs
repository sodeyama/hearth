use super::*;
use crate::broker::SignedRequest;
use hearth_client::capacity::{Answer, Command, Control};
use hearth_core::Identity;

impl Broker {
    pub(crate) fn capacity_control(
        &self,
        identity: &Identity,
        request: &SignedRequest,
        body: &Control,
    ) -> Result<Answer> {
        let account = body.request.caller();
        if body.version != 1
            || account.key != identity.public_key
            || account.member != identity.canonical_id()
            || account.guild.domain != identity.guild_domain
        {
            return Err(denied());
        }
        self.once_clock(request, Utc::now, |db, copy, now| {
            if copy {
                return Err(denied());
            }
            self.provisioned(db, account)?;
            let t = self.directory_time(now.timestamp_millis())?;
            match &body.request {
                Command::Prepare {
                    owner,
                    target,
                    audience,
                } => {
                    let challenge = self.local_challenge(db, owner, target, audience, &t)?;
                    Ok(Answer::Prepared {
                        challenge: Box::new(challenge),
                    })
                }
                Command::Update { notice } => Ok(Answer::Recorded {
                    reference: notice.body.reference(),
                    applied: self.local_update(db, notice, &t)?,
                    observed_ms: t.now,
                }),
                Command::Read { query } => {
                    let reply = self.local_capacity(db, account, query, &t)?;
                    let end = self.directory_time(Utc::now().timestamp_millis())?;
                    if end.session != t.session || !reply.answers(query, end.now) {
                        return Err(denied());
                    }
                    Ok(Answer::Directory { reply })
                }
            }
        })
    }
}
