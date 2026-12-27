use std::io::{self, IsTerminal, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use crossterm::style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor};
use crossterm::terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{execute, queue};
use unicode_width::UnicodeWidthStr;

pub struct Screen {
    stop: Arc<AtomicBool>,
    color: bool,
    armed: bool,
    #[cfg(unix)]
    signals: Vec<signal_hook::SigId>,
}

impl Screen {
    pub fn enter() -> io::Result<Self> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Err(io::Error::other(
                "interactive input and output required. Try hearth tui --once",
            ));
        }
        let screen = Self {
            stop: Arc::new(AtomicBool::new(false)),
            armed: false,
            color: std::env::var_os("NO_COLOR").is_none(),
            #[cfg(unix)]
            signals: Vec::new(),
        };
        #[cfg(unix)]
        let screen = screen.with_signals()?;
        let mut screen = screen;
        terminal::enable_raw_mode()?;
        screen.armed = true;
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            Hide,
            EnableBracketedPaste
        )?;
        Ok(screen)
    }

    #[cfg(unix)]
    fn with_signals(mut self) -> io::Result<Self> {
        use signal_hook::consts::signal::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};
        for signal in [SIGINT, SIGTERM, SIGHUP, SIGQUIT] {
            self.signals
                .push(signal_hook::flag::register(signal, self.stop.clone())?);
        }
        Ok(self)
    }

    pub fn key(&self, timeout: Duration) -> io::Result<Option<KeyCode>> {
        if self.stop.load(Ordering::Relaxed) {
            return Ok(Some(KeyCode::Char('q')));
        }
        if event::poll(timeout)? {
            return Ok(match event::read()? {
                Event::Resize(_, _) => Some(KeyCode::Null),
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    match (key.code, key.modifiers) {
                        (KeyCode::Char('c' | 'd'), KeyModifiers::CONTROL) => {
                            Some(KeyCode::Char('q'))
                        }
                        (code, KeyModifiers::NONE | KeyModifiers::SHIFT) => Some(code),
                        _ => None,
                    }
                }
                _ => None,
            });
        }
        Ok(None)
    }

    pub fn draw(&self, frame: &[String], cols: usize) -> io::Result<()> {
        let mut out = io::BufWriter::new(io::stdout().lock());
        for (n, line) in frame.iter().enumerate() {
            queue!(out, MoveTo(0, n as u16), Clear(ClearType::CurrentLine))?;
            let color = match n {
                _ if line.starts_with("> ") => Color::Green,
                _ if line.starts_with("[#") || line.contains("|  [#") => Color::Green,
                _ if line.contains("OFFLINE") || line.contains("STOPPING") => Color::Yellow,
                0 | 1 => Color::Cyan,
                2 => Color::Yellow,
                _ if n + 1 == frame.len() => Color::Cyan,
                _ => Color::Reset,
            };
            if self.color && color != Color::Reset {
                queue!(
                    out,
                    SetForegroundColor(color),
                    SetAttribute(Attribute::Bold)
                )?;
            }
            queue!(out, Print(clip(line, cols.saturating_sub(1))))?;
            if self.color && color != Color::Reset {
                queue!(out, SetAttribute(Attribute::Reset), ResetColor)?;
            }
        }
        out.flush()
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        if self.armed {
            let _ = execute!(
                io::stdout(),
                DisableBracketedPaste,
                Show,
                LeaveAlternateScreen
            );
            let _ = terminal::disable_raw_mode();
        }
        #[cfg(unix)]
        for id in self.signals.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}

pub fn clip(line: &str, width: usize) -> String {
    if line.width() <= width {
        return line.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut taken = 0;
    let mut result = String::new();
    for c in line.chars() {
        taken += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if taken >= width {
            break;
        }
        result.push(c);
    }
    result.push('~');
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_wide_names_and_combining_marks() {
        let name = "\u{6771}\u{4eac} A\u{0301}";
        assert_eq!(name.width(), 6);
        assert_eq!(clip(name, 6), name);
        assert_eq!(clip(name, 5), "\u{6771}\u{4eac}~");
        for width in 0..9 {
            assert!(clip(name, width).width() <= width);
        }
    }
}
