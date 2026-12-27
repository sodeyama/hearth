use super::state::{Data, Link};
use crossterm::event::KeyCode;

const READERS: [&str; 5] = [
    "Claude Code",
    "Codex CLI",
    "Cursor",
    "Devin Local",
    "Local LLM",
];

#[derive(Default)]
pub struct Readers {
    selecting: Option<String>,
    current: usize,
    confirm: bool,
    active: Option<String>,
}

impl Readers {
    pub fn dismiss(&mut self) {
        self.selecting = None;
        self.confirm = false;
    }

    pub fn key(&mut self, key: KeyCode, target: Option<&str>, data: &Data) -> bool {
        use KeyCode::*;
        if key == Char('!') {
            self.dismiss();
            return false;
        }
        if matches!(key, Char('x' | 'X')) {
            self.active = None;
            self.dismiss();
            return true;
        }
        if self.selecting.is_none() {
            if matches!(key, Char('v' | 'V'))
                && self.active.is_none()
                && data.link == Link::Online
                && let Some(id) = target
                && data.job(id).is_some()
            {
                self.selecting = Some(id.to_owned());
                return true;
            }
            return false;
        }
        match key {
            Esc if self.confirm => self.confirm = false,
            Esc => self.dismiss(),
            Char('y' | 'Y') if self.confirm => {
                self.active = self.selecting.take();
                self.confirm = false;
            }
            _ if self.confirm => (),
            Down | Char('j') => self.current = (self.current + 1).min(READERS.len() - 1),
            Up | Char('k') => self.current = self.current.saturating_sub(1),
            Enter => self.confirm = true,
            _ => (),
        }
        true
    }

    pub fn panel(&self, data: &Data) -> Option<Vec<String>> {
        let id = self.selecting.as_deref()?;
        let counts = data.job(id)?.shards;
        let mut out = vec![
            format!("DEMO   /   Read-only access to {id}"),
            String::new(),
            "  Select an example host. No software or account will be connected.".into(),
            String::new(),
        ];
        for (i, name) in READERS.iter().enumerate() {
            let marker = if self.current == i { ">" } else { " " };
            out.push(format!("{marker}   {name}"));
        }
        out.extend([
            String::new(),
            "  The reader sees an opaque reference and progress, for example".into(),
            format!(
                "    Verified {}/{}   Audited {}   Failed {}",
                counts.verified, counts.total, counts.audited, counts.failed
            ),
            "  No key, names, prompts, artifact text or balance.".into(),
            "  Live access needs a separate OS account. Remote tools use a copy.".into(),
            String::new(),
            if self.confirm {
                format!(
                    "  Simulate sharing just this job with {}?  Y confirm",
                    READERS[self.current]
                )
            } else {
                "  j/k select   Enter inspect scope".into()
            },
        ]);
        Some(out)
    }

    pub fn badge(&self, data: &Data) -> Option<String> {
        let id = self.active.as_deref()?;
        let counts = data.job(id)?.shards;
        Some(format!(
            "Simulated  {id} -> {}    Verified {}/{}    X revoke    N next",
            READERS[self.current], counts.verified, counts.total
        ))
    }
}
