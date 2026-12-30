use super::*;
use crate::managed::Draw;
use hearth_core::ShardOutput;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub written: String,
    pub places: Vec<u32>,
    pub accepted: i64,
}

impl Record for Sample {
    fn payload(&self) -> SigningPayload {
        let mut p = SigningPayload::new("hearth/scoped/replay/sample/v1")
            .field(&self.written)
            .field((self.places.len() as u32).to_be_bytes());
        for place in &self.places {
            p = p.field(place.to_be_bytes());
        }
        p.field(self.accepted.to_be_bytes())
    }
}

pub struct Received<'a> {
    pub(super) scope: &'a Replay<'a>,
    pub(super) sample: &'a Sample,
    pub(super) draw: Draw,
}

impl Received<'_> {
    pub fn draw(&self) -> &Draw {
        &self.draw
    }
    pub fn sample(&self) -> &Sample {
        self.sample
    }
    pub fn replay(&self) -> &Replay<'_> {
        self.scope
    }
}

impl Replay<'_> {
    pub fn draw_sample(
        &self,
        w: &Testimony,
        out: &ShardOutput,
        answers: &[f64],
        accepted: i64,
        dice: impl FnMut() -> Option<f64>,
    ) -> Option<Sample> {
        if !self.observed(accepted) || w.writer.body.observed > accepted {
            return None;
        }
        let checked = self.delivered(w, out, answers)?;
        let places = checked.draw(dice)?.places().to_vec();
        Some(Sample {
            written: w.writer.body.reference(),
            places,
            accepted,
        })
    }

    pub fn received<'a>(
        &'a self,
        w: &Testimony,
        out: &ShardOutput,
        answers: &[f64],
        signed: &'a Signed<Sample>,
    ) -> Option<Received<'a>> {
        let s = &signed.body;
        let home = &self.job.draft().review.requester.guild;
        if !self.observed(s.accepted)
            || w.writer.body.observed > s.accepted
            || s.written != w.writer.body.reference()
            || !signed.authentic(&home.key)
        {
            return None;
        }
        let draw = self.delivered(w, out, answers)?.restore_draw(&s.places)?;
        Some(Received {
            scope: self,
            sample: s,
            draw,
        })
    }
}
