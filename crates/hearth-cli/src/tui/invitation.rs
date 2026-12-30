use super::{Options, terminal::Screen};
use chrono::Utc;
use crossterm::event::KeyCode;
use hearth_client::{
    auth::sha256_hex,
    introduction::{self, Guild, Record},
    invitation::{Phase, Side, Transcript},
};
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Read},
    path::Path,
    process::ExitCode,
    time::Duration,
};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Pins {
    broker_key: String,
    peer_key: String,
}

impl Pins {
    fn read(opts: &Options) -> Option<Self> {
        if !opts.pins_stdin {
            return Some(Self {
                broker_key: opts.broker_key.clone()?,
                peer_key: opts.peer_key.clone()?,
            });
        }
        if io::stdin().is_terminal() {
            return None;
        }
        let mut bytes = Vec::new();
        io::stdin().lock().take(1025).read_to_end(&mut bytes).ok()?;
        if bytes.len() > 1024 {
            return None;
        }
        let text = std::str::from_utf8(&bytes).ok()?;
        let keys = hearth_cli::setup::input::json(text).ok()?;
        if !keys.is_object() {
            return None;
        }
        serde_json::from_value(keys).ok()
    }
}

struct Evidence {
    doc: Transcript,
    local: Side,
    opened: i64,
}

impl Evidence {
    fn read(path: &Path, opts: &Options) -> Option<Self> {
        let doc: Transcript = introduction::read(path).ok()?;
        let pins = Pins::read(opts)?;
        let home = Guild {
            domain: opts.guild.clone()?,
            key: pins.broker_key,
        };
        let opened = Utc::now().timestamp();
        let local = doc
            .local(
                &home,
                &pins.peer_key,
                &doc.invitation.body.reference(),
                opened,
            )
            .ok()?;
        Some(Self { doc, local, opened })
    }

    fn summary(&self) -> Value {
        let terms = &self.doc.invitation.body;
        let party = |side: Side| {
            let endpoint = terms.endpoint(side);
            json!({
                "side": side,
                "domain": endpoint.guild.domain,
                "origin": endpoint.origin,
                "fingerprint": sha256_hex(endpoint.guild.key.as_bytes()),
                "approved": self.doc.approval(side).is_some(),
                "confirmed": self.doc.ack(side).is_some(),
                "ended": self.doc.ending(side).is_some(),
            })
        };
        json!({
            "source": "file",
            "live": false,
            "work_access": false,
            "reference": terms.reference(),
            "inspected": self.opened,
            "expires": terms.expires,
            "phase": self.doc.phase(self.opened),
            "local": party(self.local),
            "peer": party(self.local.other()),
        })
    }

    fn lines(&self, now: i64, details: bool) -> Vec<String> {
        let t = &self.doc.invitation.body;
        let left = &t.endpoint(self.local).guild;
        let right = &t.endpoint(self.local.other()).guild;
        let mut lines = vec![
            "hearth   /   Network   /   Offline invitation".into(),
            "Signed file only   •   Local and remote status unknown".into(),
            format!("{}  <---->  {}", left.domain, right.domain),
        ];
        if now < self.opened {
            lines.push("Clock moved backwards. Close and verify the time.".to_string());
            return lines;
        }
        let phase = self.doc.phase(now);
        let relationship = match phase {
            Phase::Expired => "Expired before activation. Request a new invitation.",
            Phase::Closed => "Ended. Earlier approvals cannot reopen it.",
            Phase::Active => "Both confirmations present. Check each broker separately.",
            Phase::Agreed => "Both approved. Waiting for confirmations.",
            Phase::Pending => "Waiting for approval.",
        };
        lines.push(format!("{phase:?}    {relationship}"));
        lines.push(String::new());
        lines.push("                 Local           Peer".into());
        let party = |side| {
            if self.doc.approval(side).is_some() {
                "signed"
            } else {
                "missing"
            }
        };
        let ack = |side| {
            if self.doc.ack(side).is_some() {
                "signed"
            } else {
                "missing"
            }
        };
        lines.push(format!(
            "Approval         {:16}{}",
            party(self.local),
            party(self.local.other())
        ));
        lines.push(format!(
            "Confirmation     {:16}{}",
            ack(self.local),
            ack(self.local.other())
        ));
        for (label, side) in [("Local", self.local), ("Peer", self.local.other())] {
            let endpoint = t.endpoint(side);
            lines.push(String::new());
            lines.push(format!("{label}  {:?}   {}", side, endpoint.guild.domain));
            if let Some(end) = self.doc.ending(side) {
                lines.push(format!(
                    "Ended   {:?} at {}",
                    end.body.reason, end.body.ended
                ));
            }
            lines.push(format!(
                "Key fingerprint  {}",
                &sha256_hex(endpoint.guild.key.as_bytes())[..16]
            ));
            if details {
                lines.push(format!("Public key   {}", endpoint.guild.key));
                lines.push(format!("Origin       {}", endpoint.origin));
            }
        }
        lines.push(String::new());
        lines.push(format!("Invitation  {}", t.id));
        let when = chrono::DateTime::<Utc>::from_timestamp(t.expires, 0)
            .map(|d| d.to_rfc3339())
            .unwrap_or_else(|| t.expires.to_string());
        lines.push(format!("Activation deadline  {when}"));
        if details {
            lines.push(format!("Reference  {}", t.reference()));
        }
        lines.push("No job, GPU or credit access. No approvals on this screen.".into());
        lines
    }
}

fn interactive(doc: Evidence) -> io::Result<()> {
    let screen = Screen::enter()?;
    let mut details = false;
    let mut offset = 0_usize;
    let mut last = Vec::new();
    let mut observed = doc.opened;
    let mut backwards = false;
    loop {
        let (width, height) = crossterm::terminal::size()?;
        let cols = usize::from(width.min(500));
        let rows = usize::from(height.min(250).saturating_sub(1));
        let now = Utc::now().timestamp();
        backwards |= now < observed;
        observed = observed.max(now);
        let lines = doc.lines(if backwards { 0 } else { observed }, details);
        let body = lines
            .into_iter()
            .flat_map(|s| {
                let width = cols.saturating_sub(1).max(1);
                if s.len() <= width || !s.is_ascii() {
                    return vec![s];
                }
                s.as_bytes()
                    .chunks(width)
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .collect()
            })
            .collect::<Vec<_>>();
        let max = body.len().saturating_sub(rows);
        offset = offset.min(max);
        let mut frame = body[offset..]
            .iter()
            .take(rows)
            .cloned()
            .collect::<Vec<_>>();
        frame.resize(rows, String::new());
        frame.push(format!(
            "q quit    d keys & origins    j/k scroll    {}/{}",
            offset + 1,
            max + 1
        ));
        if frame != last {
            screen.draw(&frame, cols)?;
            last = frame;
        }
        match screen.key(Duration::from_millis(250))? {
            Some(KeyCode::Char('q') | KeyCode::Esc) => return Ok(()),
            Some(KeyCode::Char('d')) => {
                details = !details;
                offset = 0;
            }
            Some(KeyCode::Char('j') | KeyCode::Down) => offset = offset.saturating_add(1),
            Some(KeyCode::Char('k') | KeyCode::Up) => offset = offset.saturating_sub(1),
            Some(KeyCode::PageDown) => offset = offset.saturating_add(rows),
            Some(KeyCode::PageUp) => offset = offset.saturating_sub(rows),
            Some(KeyCode::Home) => offset = 0,
            Some(KeyCode::End) => offset = max,
            Some(KeyCode::Null) => last.clear(),
            _ => {}
        }
    }
}

pub fn run(path: &Path, opts: &Options) -> ExitCode {
    let Some(doc) = Evidence::read(path, opts) else {
        if opts.json {
            return crate::machine::Failure::Input.exit();
        }
        eprintln!("hearth tui: check the invitation, both keys, local domain and clock");
        return ExitCode::from(2);
    };
    if opts.json {
        return crate::machine::result(json!({"ok":true, "data":doc.summary()}));
    }
    if opts.once {
        let text = doc.lines(doc.opened, true).join("\n");
        if crate::remote::print(&(text + "\n")).is_ok() {
            return ExitCode::SUCCESS;
        }
    } else if interactive(doc).is_ok() {
        return ExitCode::SUCCESS;
    }
    eprintln!("hearth tui: terminal unavailable. Try --once");
    ExitCode::FAILURE
}
