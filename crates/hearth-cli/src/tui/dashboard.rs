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
    shutdown: super::local::Confirmation,
    control: super::device_stop::Controls,
    offset: usize,
    height: usize,
    confirm: super::confirmation::Confirmation,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub sharing: super::sharing::Sharing,
    practice: super::practice::Practice,
    readers: super::readers::Readers,
    playing: Option<String>,
    last: std::time::Instant,
}

impl Dashboard {
    pub fn new(data: Data, view: View, demo: bool) -> Self {
        let mut app = Self {
            data,
            view,
            demo,
            cursor: None,
            help: false,
            shutdown: Default::default(),
            control: Default::default(),
            offset: 0,
            height: 0,
            confirm: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            sharing: Default::default(),
            practice: Default::default(),
            readers: Default::default(),
            playing: None,
            last: std::time::Instant::now(),
        };
        app.reset_cursor();
        if app.view.page == Page::Mac {
            app.view.detail = None;
        }
        app
    }

    pub fn stale(&self) -> bool {
        self.data.link == Link::Offline
            || self.view.page == Page::Mac && self.data.inventory.is_some()
    }

    pub fn receive(&mut self, new: Data) {
        if self.view.page == Page::Mac
            && let Some(id) = self.cursor.as_deref()
            && !self
                .data
                .inventory
                .as_ref()
                .zip(new.inventory.as_ref())
                .is_some_and(|(a, b)| a.same_target(b, id))
        {
            self.cursor = None;
        }
        if self.view.page == Page::Mac
            && let Some(id) = self.view.detail.as_ref()
            && !self
                .data
                .inventory
                .as_ref()
                .zip(new.inventory.as_ref())
                .is_some_and(|(a, b)| a.same_target(b, id))
        {
            self.cursor = None;
            self.view = View::missing();
        }
        self.shutdown.recheck(new.local.as_ref());
        self.control.observe(new.inventory.as_ref());
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if self.data.scope != new.scope || new.link != Link::Online {
            self.sharing.revoke();
        }
        if new.link == Link::Offline && self.data.scope.is_some() && new.scope == self.data.scope {
            self.confirm.reset();
            self.data.link = Link::Offline;
            self.data.local = new.local;
            self.data.inventory = new.inventory;
            return;
        }
        if (self.data.scope != new.scope
            || matches!(new.link, Link::Denied | Link::Invalid | Link::Setup))
            && (self.view.page != Page::Mac || new.local.is_none())
        {
            self.cursor = None;
            self.view = self.view.on_membership_change();
        }
        self.data = new;
        let seal = self
            .view
            .detail
            .as_deref()
            .and_then(|id| self.data.review(id))
            .map(|r| r.request.seal.as_str());
        self.confirm.recheck(seal);
    }

    fn ids(&self) -> Vec<&str> {
        match self.view.page {
            Page::Network if self.demo => super::demo::WRITERS.iter().map(|w| w.0).collect(),
            Page::Network
                if self.data.link != Link::Online
                    || self.data.scope.is_none()
                    || self.data.member.is_none() =>
            {
                Vec::new()
            }
            Page::Network | Page::Jobs | Page::Results => self
                .data
                .rows(self.view.page)
                .into_iter()
                .map(|j| j.job_id.as_str())
                .collect(),
            Page::Review => self.data.proposals.iter().map(String::as_str).collect(),
            Page::Mac => self
                .data
                .inventory
                .iter()
                .flat_map(|list| list.rows())
                .map(|d| d.target.id.as_str())
                .collect(),
            _ => Vec::new(),
        }
    }

    fn reset_cursor(&mut self) {
        self.offset = 0;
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

    pub fn tick(&mut self) -> bool {
        if self.control.poll() {
            return true;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if !self.demo {
            return self.sharing.poll(&self.data);
        }
        if !self.demo
            || self.playing.is_none()
            || self.last.elapsed() < std::time::Duration::from_millis(1500)
        {
            return false;
        }
        self.advance();
        true
    }

    fn advance(&mut self) {
        let id = self.playing.clone().or_else(|| self.target());
        super::demo::advance(&mut self.data, id.as_deref());
        self.last = std::time::Instant::now();
        if !self
            .data
            .jobs
            .iter()
            .any(|j| id.as_ref().is_none_or(|id| &j.job_id == id) && j.shards.open > 0)
        {
            self.playing = None;
        }
    }

    fn target(&self) -> Option<String> {
        match self.view.page {
            Page::Network if !self.demo => self.cursor.clone(),
            Page::Jobs | Page::Results => self.view.detail.clone().or_else(|| self.cursor.clone()),
            _ => None,
        }
    }

    fn can_decide(&self) -> bool {
        let Some(review) = self.selected_review() else {
            return false;
        };
        self.data.link == Link::Online
            && !review.checking
            && review.request.expires_at > chrono::Utc::now().timestamp()
    }

    fn at_bottom(&self, review: &super::review::Review) -> bool {
        self.offset + self.height.saturating_sub(8) >= review.lines().len() + 2
    }

    pub fn viewport(&mut self, cols: u16, rows: u16) {
        self.height = if cols < 80 || rows < 24 {
            0
        } else {
            usize::from(rows.min(250))
        };
        if self.height == 0 {
            self.readers.dismiss();
            self.shutdown = Default::default();
            self.control.cancel();
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            self.sharing.cancel();
            self.confirm.reset();
        }
    }

    pub fn decision(&mut self) -> Option<super::action::Decision> {
        self.confirm.queued.take()
    }

    pub fn finish(&mut self, result: super::action::Outcome) {
        use super::action::Outcome;
        let message = match result {
            Outcome::Rejected => {
                self.tab(Page::Review);
                "Draft rejected. Nothing sent."
            }
            Outcome::Unknown(id) | Outcome::Submitted(id) => {
                if self.data.link == Link::Online && self.data.job(&id).is_some() {
                    self.view = View::at(Page::Jobs, Some(&id), "Submission verified");
                    self.reset_cursor();
                    "Job found at the broker."
                } else {
                    "Checking the job ID. No automatic retry."
                }
            }
            Outcome::Blocked => "Unable to record this decision. Review access and current terms.",
        };
        self.confirm.finish(message);
    }

    fn owner_key(&mut self, key: KeyCode) -> bool {
        use KeyCode::*;
        if self.confirm.busy {
            return true;
        }
        if self.height == 0 || self.help || !self.can_decide() {
            self.confirm.reset();
            return false;
        }
        let Some(review) = self.selected_review() else {
            return false;
        };
        if self.confirm.pending() {
            let id = review.job_id.clone();
            self.confirm.key(key, &id);
            return true;
        }
        let submit = match key {
            Enter if self.at_bottom(review) => true,
            Char('r' | 'R') => false,
            _ => {
                self.confirm.reset();
                return false;
            }
        };
        self.confirm.begin(super::action::Decision {
            draft_id: review.request.draft_id.clone(),
            seal: review.request.seal.clone(),
            submit,
        });
        true
    }

    fn footer(&self) -> String {
        if !self.demo
            && !self.help
            && self.view.page == Page::Mac
            && self.data.inventory.is_some()
            && !self.shutdown.engaged()
        {
            if let Some(hint) = self.control.hint() {
                return format!("{hint}   q quit");
            }
            if self
                .data
                .local
                .as_ref()
                .and_then(super::local::Local::target)
                .is_some()
            {
                return "j/k choose   S close intake   A close all   ! local stop   ? keys   q quit"
                    .into();
            }
            return "j/k choose   S close intake   A close all   ? keys   q quit".into();
        }
        if !self.demo
            && !self.help
            && self.view.page == Page::Mac
            && let Some(local) = &self.data.local
        {
            return self.shutdown.footer(local);
        }
        let selected = self.selected_review();
        if let Some(hint) = self.confirm.hint(selected.map(|r| r.job_id.as_str())) {
            return hint;
        }
        if let Some(review) = selected
            && self.can_decide()
            && !self.help
        {
            return if self.at_bottom(review) {
                "Enter confirm submission   R reject   j/k scroll   Esc back   q quit".into()
            } else {
                "j/k read all terms   R reject   Esc back   q quit".into()
            };
        }
        "1-5 views   j/k move   Enter inspect   Esc back   H home   ? keys   q quit".into()
    }

    pub fn key(&mut self, key: KeyCode) {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if !self.demo && matches!(key, KeyCode::Char('x' | 'X')) {
            self.sharing.revoke();
            return;
        }
        if !self.demo
            && !self.help
            && self.height > 0
            && self.view.page == Page::Mac
            && !self.shutdown.engaged()
            && let Some(inventory) = &self.data.inventory
            && self.control.key(key, inventory, self.cursor.as_deref())
        {
            return;
        }
        if !self.demo && self.owner_key(key) {
            return;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if !self.demo && self.height > 0 && !self.help {
            let target = self.target();
            if self.sharing.key(key, &self.data, target.as_deref()) {
                return;
            }
        }
        use KeyCode::*;
        if self.demo && (!self.help || matches!(key, Char('!' | 'x' | 'X'))) {
            let target = self.target();
            if self.readers.key(key, target.as_deref(), &self.data) {
                return;
            }
            let page = self.view.page;
            if self
                .practice
                .action(key, &mut self.data, &mut self.view, self.cursor.as_deref())
            {
                if page != self.view.page || self.view.detail.is_some() {
                    self.reset_cursor();
                }
                return;
            }
        }
        if !self.demo
            && !self.help
            && self.height > 0
            && self.view.page == Page::Mac
            && let Some(local) = &self.data.local
            && self.shutdown.key(key, local)
        {
            return;
        }
        match key {
            Char('?') => self.help = !self.help,
            Esc if self.help => self.help = false,
            _ if self.help => (),
            Char('n' | 'N') if self.demo => self.advance(),
            Char('p' | 'P') if self.demo && self.data.link == Link::Online => {
                self.playing = if self.playing.is_some() {
                    None
                } else {
                    let selected = self.target();
                    self.data
                        .jobs
                        .iter()
                        .find(|j| {
                            j.shards.open > 0 && selected.as_ref().is_none_or(|id| &j.job_id == id)
                        })
                        .map(|j| j.job_id.clone())
                };
                self.last = std::time::Instant::now();
            }
            Char('a' | 'A') if self.demo => super::demo::add_draft(&mut self.data),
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
                self.offset = 0;
                self.view = View::at(self.view.page, None, "Back to list");
            }
            Down | Char('j') if self.selected_review().is_some() => {
                let until = (self.selected_review().unwrap().lines().len() + 2)
                    .saturating_sub(self.height.saturating_sub(8));
                self.offset = (self.offset + 1).min(until);
            }
            Up | Char('k') if self.selected_review().is_some() => {
                self.offset = self.offset.saturating_sub(1)
            }
            _ if self.view.detail.is_some() => (),
            Enter if self.view.page == Page::Mac => (),
            Down | Char('j') | Up | Char('k') | Enter => {
                let rows = self.ids();
                let at = rows
                    .iter()
                    .position(|id| Some(*id) == self.cursor.as_deref());
                if key == Enter {
                    if let Some(n) = at {
                        let page = if self.view.page == Page::Network {
                            Page::Jobs
                        } else {
                            self.view.page
                        };
                        self.view = View::at(page, Some(rows[n]), "Selected item");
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
        let mut frame = view::banner(&self.data, self.demo);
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
            if self.data.inventory.is_some() {
                "4 Devices"
            } else if self.data.local.is_some() {
                "4 Services"
            } else {
                "4 This Mac"
            },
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
        if let Some(panel) = self.readers.panel(&self.data) {
            frame.extend(panel);
            frame.resize(rows - 1, String::new());
            frame.push("Esc back   X revoke   ! stop demo worker   q quit".into());
            return frame;
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        if let Some(panel) = self.sharing.panel() {
            frame.extend(panel);
            frame.resize(rows - 1, String::new());
            frame.push("Y grant access   Esc cancel   q quit".into());
            return frame;
        }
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
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            if !self.demo {
                frame.push("  V / X         Share one selected job / revoke access".into());
                frame.push(
                    "  4   S / A     Close intake on one / all private devices. Y confirms.".into(),
                );
                frame.push(
                    "  4   !         Stop the exact local worker supervisor. Y confirms.".into(),
                );
            }
            if self.demo {
                frame.extend([
                    "  DEMO ONLY".into(),
                    "  1   Space choose   M mode   G Guilds   Enter draft".into(),
                    "  2   V choose reader   Enter review   Y simulate   X revoke".into(),
                    "  3   Enter confirm  Y simulate   R reject".into(),
                    "  4   S offer   ! stop intake   N confirm stop".into(),
                    "  A new draft    N next report   P play / pause".into(),
                ]);
            }
        } else {
            let remote = if self.view.page == Page::Mac {
                self.data.inventory.as_ref().and_then(|v| {
                    self.control
                        .status(v)
                        .or_else(|| v.label(self.cursor.as_deref()?))
                })
            } else {
                None
            };
            frame.push(format!(
                "> {}",
                remote.as_deref().unwrap_or(self.view.reason)
            ));
            if self.demo {
                let play = if self.playing.is_some() {
                    "pause"
                } else {
                    "play"
                };
                frame.push(self.readers.badge(&self.data).unwrap_or_else(|| {
                    format!(
                        "  N next report   P {play}   A new draft   V job reader   simulated data"
                    )
                }));
            } else {
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                frame.push(self.sharing.banner());
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                frame.push(String::new());
            }
            let height = rows - frame.len() - 1;
            let body = if cols >= 120 && rows >= 36 {
                self.preview(height).unwrap_or_else(|| self.body(height))
            } else {
                self.body(height)
            };
            frame.extend(body);
        }
        frame.resize(rows - 1, String::new());
        frame.push(self.footer());
        frame
    }

    fn preview(&self, height: usize) -> Option<Vec<String>> {
        if self.view.detail.is_some()
            || !matches!(self.view.page, Page::Jobs | Page::Results)
            || self.data.jobs.is_empty()
        {
            return None;
        }
        let items = self.data.rows(self.view.page);
        let at = items
            .iter()
            .position(|job| Some(&job.job_id) == self.cursor.as_ref());
        let selected = at.map(|i| items[i].job_id.as_str());
        let mut left = vec![format!("   YOUR JOBS   /   {}", items.len()), String::new()];
        let first = (at.unwrap_or(0) + 1).saturating_sub((height - 2) / 3);
        for (index, j) in items.iter().enumerate().skip(first).take((height - 2) / 3) {
            let marker = if Some(index) == at { ">" } else { " " };
            left.push(format!("{marker}  {}", j.job_id));
            let state = if super::state::needs_report(j) {
                "report due"
            } else {
                crate::remote::state(j)
            };
            left.push(format!(
                "   {:>3}% verified    {state}",
                u64::from(j.shards.verified) * 100 / u64::from(j.shards.total)
            ));
            left.push(String::new());
        }
        let right = if let Some(id) = selected {
            let view = View::at(self.view.page, Some(id), "Preview");
            view::body(&self.data, &view, self.demo)
        } else {
            vec!["Select an experiment to preview its progress.".into()]
        };
        let mut rows = Vec::new();
        for i in 0..left.len().max(right.len()) {
            let a = left.get(i).map_or("", String::as_str);
            let b = right.get(i).map_or("", String::as_str);
            rows.push(format!("{a:38} |  {b}"));
        }
        Some(rows)
    }

    fn selected_review(&self) -> Option<&super::review::Review> {
        if self.view.page != Page::Review {
            return None;
        }
        self.data.review(self.view.detail.as_deref()?)
    }

    fn body(&self, height: usize) -> Vec<String> {
        let mut lines = view::body(&self.data, &self.view, self.demo);
        if self.demo {
            self.practice
                .render(&mut lines, &self.data, &self.view, self.cursor.as_deref());
            if self.view.page == Page::Network {
                return lines;
            }
        }
        if self.selected_review().is_some() {
            let start = self.offset.min(lines.len().saturating_sub(height - 1));
            let end = lines.len().min(start + height - 1);
            let mut body = vec![format!(
                "  j/k scroll   Lines {}-{} of {}",
                start + 1,
                end,
                lines.len()
            )];
            body.extend(lines.drain(start..end));
            return body;
        }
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
                let marker = if Some(i + first) == selected {
                    "> "
                } else {
                    "  "
                };
                if self.view.page == Page::Mac && line.starts_with("  ") {
                    line.replace_range(..2, marker);
                } else {
                    line.insert_str(0, marker);
                }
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
        assert_eq!(app.view.page, Page::Missing);
        assert!(app.cursor.is_none());
        assert!(!app.frame(80, 24).join("\n").contains("J42"));
    }

    #[test]
    fn preview_follows_the_cursor_and_never_opens_another_explicit_target() {
        let mut data = Scene::Several.data();
        data.jobs[0].name = "\u{1b}[2J\u{202e}fake\r\nname".into();
        let mut app = Dashboard::new(data, View::at(Page::Jobs, None, ""), true);
        let narrow = app.frame(80, 24).join("\n");
        assert!(!narrow.contains("Verified 6/10"));
        let wide = app.frame(120, 36).join("\n");
        assert!(wide.contains("Verified 6/10") && wide.contains("J43"));
        assert!(!wide.contains(['\u{1b}', '\u{202e}', '\r']));
        app.key(Down);
        assert!(app.frame(120, 36).join("\n").contains("Verified 0/1"));
        app.key(Enter);
        assert!(!app.frame(120, 36).join("\n").contains("J42"));
        assert!(app.frame(60, 18).join("\n").contains("Resize"));
    }

    #[test]
    fn offline_without_an_observation_does_not_announce_empty_work() {
        let mut data = Data::empty(Link::Offline);
        let scope = hearth_core::Identity::new("github:alice", "home.example", "key");
        data.scope = Some(scope.clone());
        let mut app = Dashboard::new(data, View::at(Page::Jobs, None, ""), false);
        for page in [Page::Jobs, Page::Review, Page::Results] {
            app.view = View::at(page, None, "");
            let frame = app.frame(80, 24).join("\n");
            assert!(frame.contains("No observation yet") && frame.contains("unavailable"));
            assert!(
                !frame.contains("No experiments")
                    && !frame.contains("No drafts")
                    && !frame.contains("0 active")
            );
        }
        app.view = View::at(Page::Jobs, None, "");
        let mut fresh = Scene::Active.data();
        fresh.scope = Some(scope.clone());
        app.receive(fresh);
        let active = app.frame(80, 24).join("\n");
        assert!(active.contains("J42") && active.contains("1 active"));
        let mut lost = Data::empty(Link::Offline);
        lost.scope = Some(scope.clone());
        app.receive(lost);
        let old = app.frame(80, 24).join("\n");
        assert!(old.contains("J42") && old.contains("stale") && old.contains("ago"));
        let mut restored = Scene::Idle.data();
        restored.scope = Some(scope);
        app.receive(restored);
        let idle = app.frame(80, 24).join("\n");
        assert!(idle.contains("0 active") && !idle.contains("J42") && !idle.contains("stale"));
    }

    #[test]
    fn losing_membership_distinguishes_automatic_details_from_selected_targets() {
        for (scene, job, draft) in [
            (Scene::Active, Some("J42"), None),
            (Scene::Draft, None, Some("D7")),
            (Scene::Publication, Some("J42"), None),
        ] {
            for automatic in [true, false] {
                let data = scene.data();
                let view = data.start(job, draft, "network");
                let mut app = Dashboard::new(data, view, false);
                if automatic {
                    app.key(Char('h'));
                }
                assert_eq!(app.view.detail.as_deref(), job.or(draft));
                app.receive(Data::empty(Link::Setup));
                let frame = app.frame(80, 24).join("\n");
                assert!(app.cursor.is_none() && app.view.detail.is_none());
                assert!(
                    frame.contains("No observation yet")
                        && !frame.contains("J42")
                        && !frame.contains("D7")
                );
                assert_eq!(frame.contains("First run"), automatic);
                assert_eq!(frame.contains("Target unavailable"), !automatic);
            }
        }
    }

    #[test]
    fn a_lost_connection_keeps_only_the_same_members_observation() {
        let mut data = Scene::Active.data();
        let scope = hearth_core::Identity::new("github:alice", "home.example", "public");
        data.scope = Some(scope.clone());
        let view = data.home(None, None);
        let mut app = Dashboard::new(data, view, false);
        let mut lost = Data::empty(Link::Offline);
        lost.scope = Some(scope);
        app.receive(lost);
        assert!(app.frame(80, 24).join("\n").contains("Verified 6/10"));
        let mut other = Data::empty(Link::Offline);
        other.scope = Some(hearth_core::Identity::new(
            "github:bob",
            "home.example",
            "key",
        ));
        app.receive(other);
        assert!(!app.frame(80, 24).join("\n").contains("J42"));
    }

    #[test]
    fn demo_arrivals_keep_focus_and_never_advance_real_jobs() {
        for demo in [true, false] {
            let data = Scene::Active.data();
            let view = data.home(None, None);
            let mut app = Dashboard::new(data, view, demo);
            app.key(Char('a'));
            app.key(Char('n'));
            assert_eq!(app.data.jobs[0].shards.verified, if demo { 7 } else { 6 });
            assert_eq!(app.view.detail.as_deref(), Some("J42"));
            app.key(Char('h'));
            assert_eq!(app.view.page, if demo { Page::Review } else { Page::Jobs });
            for _ in 0..8 {
                app.key(Char('n'));
            }
            app.key(Char('h'));
            assert_eq!(app.view.page, if demo { Page::Results } else { Page::Jobs });
        }
    }

    #[test]
    fn choose_available_writers_and_confirm_only_once() {
        let mut app = Dashboard::new(Scene::Idle.data(), View::at(Page::Network, None, ""), true);
        let frame = |app: &Dashboard| app.frame(80, 24).join("\n");
        app.key(Down);
        app.key(Char(' '));
        assert!(frame(&app).contains("Unavailable"));
        app.key(Down);
        app.key(Char(' '));
        app.key(Char('m'));
        assert!(frame(&app).contains("Clear current selection"));
        app.key(Esc);
        assert!(frame(&app).contains("Selected   Kai"));
        app.key(Enter);
        assert!(frame(&app).contains("Only Kai"));
        app.key(Enter);
        app.key(Enter);
        assert!(app.data.jobs.is_empty());
        app.key(Char('y'));
        app.key(Char('y'));
        assert_eq!(app.data.jobs.len(), 1);
        assert!(frame(&app).contains("Kai   #01  running"));
    }

    #[test]
    fn refusing_a_draft_never_runs_it_and_stop_is_global() {
        let data = Scene::Draft.data();
        let view = data.home(None, None);
        let mut app = Dashboard::new(data, view, true);
        app.key(Char('r'));
        assert!(app.data.proposals.is_empty());
        assert_eq!(app.data.jobs.len(), 1);
        app.key(Char('4'));
        app.key(Char('s'));
        assert_eq!(app.data.supply, super::super::state::Supply::Off);
        app.key(Char('y'));
        app.key(Char('2'));
        app.key(Char('!'));
        assert!(app.frame(80, 24).join("\n").contains("STOPPING"));
        app.key(Char('n'));
        assert_eq!(app.data.supply, super::super::state::Supply::Off);
    }
}
