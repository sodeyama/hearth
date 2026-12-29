use super::window::{Preserved, Source, Window};
use super::*;
use super::{
    fund,
    provider::{document, reservation},
    screen::Live,
};
use hearth_client::scoped::{ExecutionFile, RegisteredExecution};
use hearth_client::scoped::{PrivateDelivery, Replay, Testimony, Trial};
use hearth_core::ShardOutput;

pub(super) fn current<'a>(
    p: &Broker,
    h: &Broker,
    v: &'a Live<'_>,
    x: &ScopedOffer<'_>,
    t: &'a Trial,
) -> Result<Replay<'a>> {
    let s = &t.selection;
    let w = &s.route.willing.body;
    let budget = &t.budget;
    let prep = &budget.preparation;
    if w.requester.guild == w.writer.guild
        || v.row.job.draft().workload.verifier.is_some()
        || !v.row.job.draft().assignment.score_guilds.is_empty()
        || fund::existing(v.pair.provider, s)?.as_ref() != Some(prep)
    {
        return Err(denied());
    }
    let charge = fund::ready(p, h, v, x, s, &prep.limits)?.ok_or_else(denied)?;
    let saved = v
        .pair
        .home
        .query_row(
            "SELECT proof FROM scoped_commitments WHERE choice=?1",
            [s.choice.body.reference()],
            |r| r.get::<_, Vec<u8>>(0),
        )
        .optional()?;
    if saved != Some(document(budget)?) || !budget.matches_choice(s, charge, v.now) {
        return Err(denied());
    }
    let replay = t
        .replay(
            &v.row.file,
            v.row.at,
            v.doc.as_ref(),
            v.row.file.requester(),
            &x.provision.machine.body.host.owner,
            v.now,
        )
        .ok_or_else(denied)?;
    if !replay.observed(v.now) {
        return Err(denied());
    }
    Ok(replay)
}

pub(super) fn prior(
    v: &Live<'_>,
    t: &Trial,
    capture: Option<&PrivateDelivery>,
) -> Result<Option<Testimony>> {
    let db = v.pair.provider;
    let proof = capture.map(document).transpose()?;
    let row = db
        .query_row(
            "SELECT rehearsal,approval,testimony,?2 IS NULL OR private_proof=?2,recorded_ms
        FROM scoped_witnesses WHERE bid=?1",
            params![t.selection.bid.body.reference(), proof],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, bool>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((tag, approval, data, matches, at)) = row else {
        return Ok(None);
    };
    let testimony: Testimony = decode(&data).map_err(|_| denied())?;
    if !matches
        || tag != t.approval.body.reference()
        || approval != document(&t.approval)?
        || !(testimony.writer.body.observed..=v.now).contains(&at)
        || at >= t.approval.body.expires
    {
        return Err(denied());
    }
    Ok(Some(testimony))
}

impl Broker {
    pub fn witness_scoped_trial(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        t: &Trial,
        capture: &PrivateDelivery,
        out: &ShardOutput,
    ) -> Result<Testimony> {
        self.witness_trial_at(home, x, t, capture, out, || Utc::now().timestamp_millis())
    }

    pub(in crate::broker::managed) fn witness_trial_at(
        &self,
        home: &Broker,
        x: &ScopedOffer<'_>,
        t: &Trial,
        capture: &PrivateDelivery,
        out: &ShardOutput,
        clock: impl FnMut() -> i64,
    ) -> Result<Testimony> {
        self.with_active(home, x, clock, |v| {
            let r = current(self, home, v, x, t)?;
            let s = &t.selection;
            let tag = s.bid.body.reference();
            let key = &s.route.willing.body.writer.guild.key;
            let pin = reservation(v.pair.provider, &tag, key)?;
            let state = (x.local)().ok_or_else(denied)?;
            let db = v.pair.provider;
            let (device, enrolled) = self.verify_binding(db, state.host)?;
            let data = db.query_row(
                "SELECT evidence FROM managed_bindings WHERE execution=?1 AND enrolled_ms=?2",
                params![state.host.device.execution, enrolled],
                |r| r.get::<_, Vec<u8>>(0),
            )?;
            let registered = RegisteredExecution {
                device,
                enrolled,
                registration: decode(&data).map_err(|_| denied())?,
            };
            let file = ExecutionFile {
                local: &state,
                registered: &registered,
                provision: x.provision,
                binding: &pin.binding,
            };
            let until = t.approval.body.expires;
            if let Some(old) = prior(v, t, Some(capture))? {
                let (data, at) = db.query_row(
                    "SELECT prior_window,recorded_ms FROM scoped_witnesses WHERE bid=?1",
                    [&tag],
                    |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)),
                )?;
                let archive = Preserved::read(&data)?;
                archive.verify(&r, &pin, capture, out, at)?;
                if old.writer != capture.writer
                    || r.delivered(&old, out, &[]).is_none()
                    || registered.registration != archive.source.registered.registration
                    || registered.enrolled != archive.source.registered.enrolled
                    || registered.device.registered_at
                        != archive.source.registered.device.registered_at
                    || x.provision
                        .authorized_until(&v.row.job, x.route, &state, v.doc.as_ref(), v.now)
                        .is_none()
                {
                    return Err(denied());
                }
                return Ok((old, until));
            }
            let original = r
                .capture_return(&file, capture, out, &[])
                .ok_or_else(denied)?;
            if !r.witnessing(&file, &original, capture, out, &[]) {
                return Err(denied());
            }
            let source = Source {
                registered,
                original,
            };
            let writer = capture.writer.clone();
            let operator = writer
                .body
                .clone()
                .sign(self.control_key.as_ref().ok_or_else(denied)?)
                .map_err(|_| denied())?;
            let testimony = Testimony { writer, operator };
            r.delivered(&testimony, out, &[]).ok_or_else(denied)?;
            let proof = document(capture)?;
            let window = Window::record(
                pin.binding.body.reference(),
                &proof,
                &document(&source)?,
                &state,
                v.now,
            )
            .sign(self.control_key.as_ref().ok_or_else(denied)?)
            .map_err(|_| denied())?;
            let archive = Preserved { window, source };
            archive.verify(&r, &pin, capture, out, v.now)?;
            v.pair.provider.execute(
                "INSERT INTO scoped_witnesses
                (rehearsal,bid,approval,testimony,prior_window,private_proof,recorded_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![
                    t.approval.body.reference(),
                    tag,
                    document(&t.approval)?,
                    document(&testimony)?,
                    document(&archive)?,
                    proof,
                    v.now
                ],
            )?;
            Ok((testimony, until))
        })
    }
}
