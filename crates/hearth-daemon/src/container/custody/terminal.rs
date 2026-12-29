use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Terminal {
    id: String,
    image: String,
    binding: String,
    started: String,
    finished: String,
    code: u8,
    oom: bool,
}

impl Terminal {
    pub fn fingerprint(&self) -> Hash {
        let payload = SigningPayload::new("hearth/container/exit/v1")
            .field(&self.id)
            .field(&self.image)
            .field(&self.binding)
            .field(&self.started)
            .field(&self.finished)
            .field([self.code])
            .field([u8::from(self.oom)]);
        Sha256::digest(payload.as_bytes()).into()
    }

    pub fn status(&self) -> State {
        State::Exited {
            code: self.code,
            oom: self.oom,
        }
    }

    pub fn unit(&self) -> &str {
        &self.id
    }

    pub fn matches(&self, unit: &Unit) -> bool {
        self.id == unit.id() && self.image == unit.image && self.binding == unit.binding.label()
    }

    pub fn check_removal(&self, unit: &Unit, reply: &[u8]) -> io::Result<()> {
        if !self.matches(unit) || reply.len() > 65 || line(reply)? != self.id {
            return Err(unknown());
        }
        Ok(())
    }
}

impl Unit {
    pub fn corroborate(&self, before: &[u8], wait: &[u8], after: &[u8]) -> io::Result<Terminal> {
        let (first, state) = self.observation(before)?;
        let State::Exited { code, oom } = state else {
            return Err(unknown());
        };
        if wait.len() > 4 || line(wait)? != code.to_string() || self.observation(after)?.0 != first
        {
            return Err(unknown());
        }
        Ok(Terminal {
            id: first.id,
            image: first.image,
            binding: first.binding,
            started: first.started,
            finished: first.finished,
            code,
            oom,
        })
    }
}
