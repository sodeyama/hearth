use super::*;
use super::{
    history,
    panel::Panel,
    receive::{self, Answer},
};
use hearth_client::{
    invitation::Transcript,
    scoped::{Received, Trial},
};

pub(super) struct Case {
    pub row: Saved,
    pub trial: Trial,
    link: Option<Transcript>,
    pub answer: Answer,
}

impl Case {
    pub(super) fn load(db: &Connection, tag: &str) -> Result<Self> {
        if !is_lower_hex(tag, 64) {
            return Err(denied());
        }
        let item = db
            .query_row(
                "SELECT c.job,c.bid_reference,k.proof,s.approval
            FROM scoped_samples s JOIN scoped_commitments k ON s.choice=k.choice
            JOIN scoped_choices c ON c.reference=k.choice WHERE s.rehearsal=?1",
                [tag],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                        r.get::<_, Vec<u8>>(3)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(denied)?;
        let row = saved(db, &item.0)?.ok_or_else(denied)?;
        let old = history::prior(db, &row, &item.1)?.ok_or_else(denied)?;
        let trial = Trial {
            selection: old.selection,
            budget: decode(&item.2).map_err(|_| denied())?,
            approval: decode(&item.3).map_err(|_| denied())?,
        };
        if trial.approval.body.reference() != tag {
            return Err(denied());
        }
        let answer = receive::read(db, &trial)?.ok_or_else(denied)?;
        Ok(Self {
            row,
            trial,
            link: old.link,
            answer,
        })
    }

    pub(super) fn review<T>(
        &self,
        db: &Connection,
        now: i64,
        apply: impl FnOnce(&Received<'_>, &Panel) -> Result<T>,
    ) -> Result<T> {
        let w = &self.trial.selection.route.willing.body;
        if w.writer.guild == w.requester.guild
            || !self.row.job.draft().assignment.score_guilds.is_empty()
        {
            return Err(denied());
        }
        let replay = self
            .trial
            .replay(
                &self.row.file,
                self.row.at,
                self.link.as_ref(),
                self.row.file.requester(),
                &w.writer,
                now,
            )
            .ok_or_else(denied)?;
        let a = self.answer.checked(&replay)?;
        let panel = Panel::open(db, &a, now)?;
        if panel.pending.is_some() {
            return Err(denied());
        }
        apply(&a, &panel)
    }
}
