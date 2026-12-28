use super::action::Decision;
use crossterm::event::KeyCode;

#[derive(Default)]
pub struct Confirmation {
    intent: Option<Decision>,
    typed: String,
    pub queued: Option<Decision>,
    pub busy: bool,
    notice: Option<&'static str>,
}

impl Confirmation {
    pub fn reset(&mut self) {
        self.intent = None;
        self.typed.clear();
        self.notice = None;
    }

    pub fn pending(&self) -> bool {
        self.intent.is_some()
    }

    pub fn begin(&mut self, action: Decision) {
        self.reset();
        self.intent = Some(action);
    }
    pub fn recheck(&mut self, seal: Option<&str>) {
        if self
            .intent
            .as_ref()
            .is_some_and(|a| Some(a.seal.as_str()) != seal)
        {
            self.reset()
        }
    }
    pub fn key(&mut self, key: KeyCode, job_id: &str) {
        let Some(action) = &self.intent else { return };
        let code = &job_id[job_id.len() - 6..];
        match key {
            KeyCode::Esc => self.reset(),
            KeyCode::Char('y' | 'Y') if !action.submit => self.confirm(),
            _ if !action.submit => (),
            KeyCode::Char(c) if c.is_ascii_hexdigit() && self.typed.len() < 6 => {
                self.typed.push(c.to_ascii_lowercase())
            }
            KeyCode::Backspace => {
                self.typed.pop();
            }
            KeyCode::Enter if self.typed == code => self.confirm(),
            KeyCode::Enter => self.typed.clear(),
            _ => (),
        }
    }

    fn confirm(&mut self) {
        self.queued = self.intent.take();
        self.busy = true;
        self.typed.clear();
    }

    pub fn finish(&mut self, message: &'static str) {
        self.busy = false;
        self.reset();
        self.notice = Some(message);
    }

    pub fn hint(&self, job_id: Option<&str>) -> Option<String> {
        if self.busy {
            return Some("Checking the decision ...".into());
        }
        if let Some(action) = &self.intent {
            if !action.submit {
                return Some("Reject this draft?  Y reject   Esc back".into());
            }
            let id = job_id?;
            let code = &id[id.len() - 6..];
            return Some(format!(
                "Submit and accept publication? Type {code} + Enter   [{:6}]   Esc back",
                self.typed
            ));
        }
        self.notice.map(str::to_owned)
    }
}
