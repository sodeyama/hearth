use super::*;
use hearth_client::managed::{Ending, Handback, Proof, Stage, Surrender};

type Retired = (Signed<Handback>, Option<Signed<Surrender>>);

pub(super) fn check(db: &Connection, pin: &Barrier, p: &Proof, at: i64, now: i64) -> Result<()> {
    let r = &p.report.body;
    if !matches!(r.stage, Stage::Exited | Stage::Returned) {
        return Ok(());
    }
    let a = Attempt::read(db, &pin.grant)?;
    let award = a.award()?;
    let g = &award.grant.body;
    if a.permission.policy.host != pin.host
        || g.attempt != pin.attempt
        || g.reservation != pin.reservation
        || g.reference() != pin.grant
    {
        return Err(denied());
    }
    let (state, recorded, raw) = db.query_row(
        "SELECT state,returned_ms,release FROM managed_attempts WHERE reference=?1",
        [&pin.grant],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<Vec<u8>>>(2)?,
            ))
        },
    )?;
    if state == "held" && r.stage == Stage::Exited && recorded.is_none() && raw.is_none() {
        return Ok(());
    }
    let back = recorded.ok_or_else(denied)?;
    let raw = raw.ok_or_else(denied)?;
    let proof = match state.as_str() {
        "accepted" => {
            let h: Signed<Handback> = serde_json::from_slice(&raw).map_err(|_| denied())?;
            if h.body.ending != Ending::Finished || bytes(&h)? != raw {
                return Err(denied());
            }
            h
        }
        "expired" | "surrendered" => {
            let exit: Retired = serde_json::from_slice(&raw).map_err(|_| denied())?;
            if bytes(&exit)? != raw {
                return Err(denied());
            }
            match &exit.1 {
                Some(s)
                    if state == "surrendered"
                        && s.gives_up(&pin.host, &a.request, &a.decision, &exit.0, back) => {}
                None if state == "expired"
                    && back >= award.permit.body.expires
                    && exit.0.body.ending != Ending::Finished => {}
                _ => return Err(denied()),
            }
            exit.0
        }
        _ => return Err(denied()),
    };
    if back > now
        || !proof.returned(&pin.host, &a.request, &a.decision, back)
        || proof.body.exit != r.exit
        || r.stage == Stage::Returned
            && (back > at
                || proof.body.observed > r.observed
                || proof.body.reference() != r.handback)
    {
        return Err(denied());
    }
    Ok(())
}
