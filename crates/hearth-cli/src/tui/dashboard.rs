use crossterm::event::KeyCode;

use super::state::{Data, Link, Page, View};
use super::view;

const TABS: [Page; 5] = [
    Page::Network,
    Page::Jobs,
    Page::Review,
    Page::Mac,
    Page::Results,
];

pub struct Dashboard {
    data: Data,
    view: View,
    demo: bool,
    cursor: Option<String>,
    help: bool,
}

impl Dashboard {
    pub fn new(data: Data, view: View, demo: bool) -> Self {
        let mut app = Self {
            data,
            view,
            demo,
            cursor: None,
            help: false,
        };
        app.reset_cursor();
        app
    }

    pub fn receive(&mut self, new: Data) {
        if new.link == Link::Offline && self.data.scope.is_some() && new.scope == self.data.scope {
            self.data.link = Link::Offline;
            return;
        }
        if self.data.scope != new.scope
            || matches!(new.link, Link::Denied | Link::Invalid | Link::Setup)
        {
            self.cursor = None;
            self.view = View::at(Page::Network, None, "Check membership");
        }
        self.data = new;
    }

    fn ids(&self) -> Vec<&str> {
        match self.view.page {
            Page::Jobs | Page::Results => self
                .data
                .rows(self.view.page)
                .into_iter()
                .map(|j| j.job_id.as_str())
                .collect(),
            Page::Review => self.data.proposals.iter().map(String::as_str).collect(),
            _ => Vec::new(),
        }
    }

    fn reset_cursor(&mut self) {
        self.cursor = self
            .view
            .detail
            .clone()
            .or_else(|| self.ids().first().map(|id| (*id).to_owned()));
    }

    fn tab(&mut self, page: Page) {
        self.view = View::at(page, None, "Choose a view");
        self.reset_cursor();
    }

    pub fn key(&mut self, key: KeyCode) {
        use KeyCode::*;
        match key {
            Char('?') => self.help = !self.help,
            Esc if self.help => self.help = false,
            _ if self.help => (),
            Char('h' | 'H') => {
                self.view = self.data.home(None, None);
                self.reset_cursor();
            }
            Char(c @ '1'..='5') => self.tab(TABS[c as usize - '1' as usize]),
            Tab => {
                let current = TABS.iter().position(|p| *p == self.view.page).unwrap_or(4);
                self.tab(TABS[(current + 1) % TABS.len()]);
            }
            Esc if self.view.detail.is_some() => {
                self.view = View::at(self.view.page, None, "Back to list");
            }
            _ if self.view.detail.is_some() => (),
            Down | Char('j') | Up | Char('k') | Enter => {
                let rows = self.ids();
                let at = rows
                    .iter()
                    .position(|id| Some(*id) == self.cursor.as_deref());
                if key == Enter {
                    if let Some(n) = at {
                        self.view = View::at(self.view.page, Some(rows[n]), "Selected item");
                    }
                    return;
                }
                let next = match at {
                    None => 0,
                    Some(n) if matches!(key, Down | Char('j')) => (n + 1).min(rows.len() - 1),
                    Some(n) => n.saturating_sub(1),
                };
                self.cursor = rows.get(next).map(|id| (*id).to_owned());
            }
            _ => (),
        }
    }

    pub fn frame(&self, cols: usize, rows: usize) -> Vec<String> {
        let mut frame = Vec::from(view::banner(&self.data, self.demo));
        if cols < 80 || rows < 24 {
            frame.push("Resize to 80x24    q quit".into());
            frame.resize(rows, String::new());
            return frame;
        }
        let mut tabs = String::new();
        for (page, name) in TABS.iter().zip([
            "1 Network",
            "2 Jobs",
            "3 Review",
            "4 This Mac",
            "5 Results + ledger",
        ]) {
            if *page == self.view.page {
                tabs.push_str(&format!("[{name}] "));
            } else {
                tabs.push_str(&format!(" {name}  "));
            }
        }
        frame.push(tabs);
        frame.push("-".repeat(cols - 1));
        if self.help {
            frame.extend([
                "KEYS".into(),
                "  1..5 / Tab    Switch views".into(),
                "  Up / Down     Move selection   (k / j)".into(),
                "  Enter / Esc   Inspect or return".into(),
                "  H             Choose a view from current observations".into(),
                "  q / Ctrl+C    Close this view. Jobs continue.".into(),
                "  ? / Esc       Close help".into(),
            ]);
        } else {
            frame.push(format!("> {}", self.view.reason));
            frame.push(String::new());
            let body = self.body(rows - 7);
            frame.extend(body);
        }
        frame.resize(rows - 1, String::new());
        frame.push(
            "1-5 views   j/k move   Enter inspect   Esc back   H home   ? keys   q quit".into(),
        );
        frame
    }

    fn body(&self, height: usize) -> Vec<String> {
        let mut lines = view::lines(&self.data, &self.view, self.demo).split_off(4);
        let ids = self.ids();
        if self.view.detail.is_none() && !ids.is_empty() && lines.len() >= ids.len() {
            let n = lines.len() - ids.len();
            let selected = ids
                .iter()
                .position(|id| Some(*id) == self.cursor.as_deref());
            let index = selected.unwrap_or(0);
            let first = (index + 1).saturating_sub(height.saturating_sub(n));
            lines.drain(n..n + first);
            for (i, line) in lines[n..].iter_mut().enumerate() {
                line.insert_str(
                    0,
                    if Some(i + first) == selected {
                        "> "
                    } else {
                        "  "
                    },
                );
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::super::demo::Scene;
    use super::*;
    use KeyCode::*;

    #[test]
    fn notices_never_move_selection_and_removed_targets_stay_missing() {
        let data = Scene::Several.data();
        let mut app = Dashboard::new(data, View::at(Page::Jobs, None, ""), true);
        app.key(Down);
        assert_eq!(app.cursor.as_deref(), Some("J43"));
        app.receive(Scene::Draft.data());
        app.key(Enter);
        assert!(app.view.detail.is_none());
        assert_eq!(app.view.page, Page::Jobs);
        app.key(Char('h'));
        assert_eq!(app.view.detail.as_deref(), Some("D7"));
        app.key(Char('2'));
        app.key(Enter);
        assert_eq!(app.view.detail.as_deref(), Some("J42"));
        app.receive(Data::empty(Link::Denied));
        assert!(app.cursor.is_none());
        assert!(!app.frame(80, 24).join("\n").contains("J42"));
    }
}
