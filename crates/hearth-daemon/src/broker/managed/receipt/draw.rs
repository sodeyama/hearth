use super::*;
use hearth_core::{SecretKey, SigningPayload, verify_signature};

#[derive(PartialEq, Eq)]
pub(in crate::broker::managed) struct Selection {
    pub(super) sample: Vec<u8>,
    pub(super) hours: u32,
    pub(super) signature: Option<String>,
    legacy: Option<Vec<u8>>,
}

impl Selection {
    fn payload(&self, slot: &str, ack: &Accepted) -> SigningPayload {
        SigningPayload::new("hearth/managed/audit-draw/v1")
            .field(slot)
            .field(ack.reference())
            .field(self.hours.to_be_bytes())
            .field(&self.sample)
    }

    pub(super) fn sign(
        key: &SecretKey,
        slot: &str,
        ack: &Accepted,
        hours: u32,
        sample: Vec<u8>,
    ) -> Self {
        let mut selected = Self {
            sample,
            hours,
            signature: None,
            legacy: None,
        };
        selected.signature = Some(key.sign(&selected.payload(slot, ack)));
        selected
    }

    pub(in crate::broker::managed) fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            sample: row.get("draw")?,
            hours: row.get("hours")?,
            signature: row.get("draw_signature")?,
            legacy: row.get("legacy_draw")?,
        })
    }

    pub(in crate::broker::managed) fn verify(
        &self,
        key: &str,
        slot: &str,
        ack: &Accepted,
    ) -> Result<Vec<u32>> {
        match (&self.signature, &self.legacy) {
            (Some(signature), None) => verify_signature(key, &self.payload(slot, ack), signature)
                .map_err(|_| inconsistent())?,
            (None, Some(copy)) if *copy == self.sample => {}
            _ => return Err(inconsistent()),
        }
        let places: Vec<u32> = serde_json::from_slice(&self.sample).map_err(|_| inconsistent())?;
        if places.is_empty()
            || places.len() > most_to_score(u32::MAX) as usize
            || !places.is_sorted_by(|a, b| a < b)
            || serde_json::to_vec(&places).map_err(|_| inconsistent())? != self.sample
        {
            return Err(inconsistent());
        }
        Ok(places)
    }
}
