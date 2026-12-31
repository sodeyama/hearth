use chrono::{DateTime, Utc};
use hearth_client::api::{JobStatus, MemberStatus};
use hearth_core::EscrowStatus;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Network,
    Jobs,
    Review,
    Mac,
    Results,
    Missing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Setup,
    Online,
    Offline,
    Denied,
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Supply {
    Off,
    Running,
    Stopping,
}

pub struct Data {
    pub link: Link,
    pub scope: Option<hearth_core::Identity>,
    pub observed: Option<DateTime<Utc>>,
    pub member: Option<MemberStatus>,
    pub jobs: Vec<JobStatus>,
    pub proposals: Vec<String>,
    pub incomplete_inbox: bool,
    pub delivered: Vec<(String, String)>,
    pub reviews: Vec<super::review::Review>,
    pub supply: Supply,
    pub local: Option<super::local::Local>,
    pub inventory: Option<super::inventory::Inventory>,
}

impl Data {
    pub fn empty(link: Link) -> Self {
        Self {
            link,
            scope: None,
            observed: None,
            member: None,
            jobs: Vec::new(),
            proposals: Vec::new(),
            incomplete_inbox: false,
            delivered: Vec::new(),
            reviews: Vec::new(),
            supply: Supply::Off,
            local: None,
            inventory: None,
        }
    }

    pub fn job(&self, id: &str) -> Option<&JobStatus> {
        self.jobs.iter().find(|j| j.job_id == id)
    }

    pub fn rows(&self, page: Page) -> Vec<&JobStatus> {
        let mut jobs: Vec<_> = self.jobs.iter().collect();
        match page {
            Page::Results => jobs.sort_by_key(|j| {
                (
                    !needs_report(j),
                    j.escrow.deadline.is_none(),
                    j.escrow.deadline,
                    &j.job_id,
                )
            }),
            _ => jobs.sort_by_key(|j| (!tracking(j), std::cmp::Reverse(j.submitted_at), &j.job_id)),
        }
        jobs
    }

    pub fn start(&self, job: Option<&str>, draft: Option<&str>, preferred: &str) -> View {
        if job.is_none()
            && draft.is_none()
            && (self.local.as_ref().is_some_and(|l| l.only || l.stopping())
                || self.inventory.as_ref().is_some_and(|v| v.waiting()))
        {
            return self.home(job, draft);
        }
        if self.link == Link::Online
            && self.supply != Supply::Stopping
            && job.is_none()
            && draft.is_none()
        {
            let page = match preferred {
                "network" => Page::Network,
                "jobs" => Page::Jobs,
                "review" => Page::Review,
                "devices" => Page::Mac,
                "results" => Page::Results,
                _ => return self.home(job, draft),
            };
            return View::at(page, None, "Console preference");
        }
        self.home(job, draft)
    }

    pub fn home(&self, job: Option<&str>, draft: Option<&str>) -> View {
        use Page::*;
        if let Some(local) = &self.local
            && job.is_none()
            && draft.is_none()
        {
            if local.stopping() {
                return View::at(Mac, None, "Worker shutdown unconfirmed");
            }
            if local.only {
                return View::at(Mac, None, "Local profile");
            }
        }
        if job.is_none() && draft.is_none() && self.inventory.as_ref().is_some_and(|v| v.waiting())
        {
            return View::at(Mac, None, "Device stop awaiting confirmation");
        }
        if self.supply == Supply::Stopping && job.is_none() && draft.is_none() {
            return View::at(Mac, None, "Waiting for the worker to stop");
        }
        if matches!(self.link, Link::Setup | Link::Denied | Link::Invalid) {
            return if job.is_some() || draft.is_some() {
                View::missing()
            } else {
                View::at(Network, None, "Check membership")
            };
        }
        if let Some(id) = job {
            return if self.job(id).is_some() {
                View::at(Jobs, Some(id), "Requested experiment")
            } else {
                View::missing()
            };
        }
        if let Some(id) = draft {
            if let Some((_, submitted)) = self.delivered.iter().find(|(d, _)| d == id) {
                return View::at(Jobs, Some(submitted), "Submitted experiment");
            }
            return if self.proposals.iter().any(|d| d == id) {
                View::at(Review, Some(id), "Requested draft")
            } else {
                View::missing()
            };
        }
        let active = || {
            self.jobs
                .iter()
                .filter(|j| tracking(j))
                .map(|j| j.job_id.as_str())
        };
        if self.link == Link::Offline {
            return choose(Jobs, active(), "Last observation before connection loss")
                .unwrap_or_else(|| View::at(Network, None, "Waiting for the broker"));
        }
        let due = self
            .jobs
            .iter()
            .filter(|j| needs_report(j))
            .map(|j| j.job_id.as_str());
        choose(Results, due, "Publication report due")
            .or_else(|| {
                choose(
                    Review,
                    self.proposals.iter().map(String::as_str),
                    "Needs your review",
                )
            })
            .or_else(|| choose(Jobs, active(), "Experiments in progress"))
            .unwrap_or_else(|| {
                if self.supply == Supply::Running {
                    View::at(Mac, None, "Sharing compute")
                } else {
                    View::at(Network, None, "Explore the network")
                }
            })
    }
}

pub fn tracking(job: &JobStatus) -> bool {
    job.closed_at.is_none()
        || (job.shards.verified > 0
            && job.artifact_sha256.is_none()
            && job.escrow.status == EscrowStatus::Locked)
}

pub fn needs_report(job: &JobStatus) -> bool {
    job.closed_at.is_some()
        && job.artifact_sha256.is_some()
        && job.shards.verified > 0
        && job.escrow.status == EscrowStatus::Locked
        && job.escrow.claim.is_none()
}

#[derive(Debug, PartialEq, Eq)]
pub struct View {
    pub page: Page,
    pub detail: Option<String>,
    pub reason: &'static str,
    automatic: bool,
}

impl View {
    pub fn at(page: Page, detail: Option<&str>, reason: &'static str) -> Self {
        Self {
            page,
            detail: detail.map(str::to_owned),
            reason,
            automatic: false,
        }
    }

    pub(super) fn on_membership_change(&self) -> Self {
        if self.page == Page::Missing || (self.detail.is_some() && !self.automatic) {
            Self::missing()
        } else {
            Self::at(Page::Network, None, "Check membership")
        }
    }

    pub(super) fn missing() -> Self {
        Self::at(Page::Missing, None, "Target unavailable")
    }
}

fn choose<'a>(
    page: Page,
    mut ids: impl Iterator<Item = &'a str>,
    reason: &'static str,
) -> Option<View> {
    let first = ids.next()?;
    let detail = ids.next().is_none().then_some(first);
    Some(View {
        automatic: true,
        ..View::at(page, detail, reason)
    })
}

#[cfg(test)]
mod tests {
    use super::super::demo::Scene;
    use super::*;
    use hearth_client::api::PublicationClaim;

    #[test]
    fn explicit_targets_never_fall_back_to_another_draft() {
        let mut data = Data::empty(Link::Online);
        data.proposals.push("mine".into());
        assert_eq!(data.home(None, None).detail.as_deref(), Some("mine"));
        assert_eq!(data.home(None, Some("other")).page, Page::Missing);
        assert_eq!(data.home(Some("other"), None).page, Page::Missing);
        data.link = Link::Denied;
        assert_eq!(data.home(None, Some("mine")).page, Page::Missing);
    }
    #[test]
    fn explicit_target_and_stop_precedence_cover_all_connection_states() {
        use Page::*;
        let mut data = Scene::Stop.data();
        for link in [Link::Denied, Link::Invalid, Link::Setup] {
            data.link = link;
            assert_eq!(data.start(None, None, "jobs").page, Mac);
            for (job, draft) in [(Some("J42"), None), (None, Some("D7"))] {
                assert_eq!(data.start(job, draft, "jobs"), View::missing());
            }
        }
        data.link = Link::Online;
        assert_eq!(data.start(Some("J42"), None, "results").page, Jobs);
        assert_eq!(data.start(None, Some("D7"), "jobs").page, Review);
        assert_eq!(data.start(None, None, "results").page, Mac);
        let mut data = Scene::Publication.data();
        data.supply = Supply::Running;
        data.jobs.push(Scene::Active.data().jobs.pop().unwrap());
        data.jobs[1].job_id = "J55".to_owned();
        assert_eq!(data.home(None, None).page, Results);
        data.link = Link::Offline;
        assert_eq!(data.home(None, None).detail.as_deref(), Some("J55"));
        data.link = Link::Online;
        data.jobs.remove(0);
        assert_eq!(data.home(None, None).page, Review);
        data.proposals.clear();
        assert_eq!(data.home(None, None).page, Jobs);
        data.jobs.clear();
        assert_eq!(data.home(None, None).page, Mac);
        data.supply = Supply::Off;
        assert_eq!(data.home(None, None).page, Network);
    }

    #[test]
    fn start_is_scoped_and_deterministic() {
        use Page::*;
        for (scene, page, id) in [
            (Scene::First, Network, None),
            (Scene::Idle, Network, None),
            (Scene::Active, Jobs, Some("J42")),
            (Scene::Several, Jobs, None),
            (Scene::Draft, Review, Some("D7")),
            (Scene::Publication, Results, Some("J42")),
            (Scene::Worker, Mac, None),
            (Scene::Offline, Jobs, Some("J42")),
            (Scene::Stop, Mac, None),
        ] {
            let data = scene.data();
            let start = data.home(None, None);
            assert_eq!((start.page, start.detail.as_deref()), (page, id));
        }
        let state = Scene::Stop.data();
        assert_eq!(state.home(Some("J42"), None).page, Jobs);
        assert_eq!(state.home(None, Some("D7")).page, Review);
        assert_eq!(state.home(Some("J43"), None).page, Missing);
        assert_eq!(state.home(None, Some("D8")).page, Missing);
    }

    #[test]
    fn put_reports_in_deadline_order_without_hiding_other_results() {
        let mut data = Scene::Publication.data();
        let mut first = data.jobs[0].clone();
        first.job_id = "J91".into();
        first.escrow.deadline = Some(chrono::Utc::now());
        data.jobs.push(first);
        assert_eq!(data.home(None, None).page, Page::Results);
        assert!(data.home(None, None).detail.is_none());
        assert_eq!(data.rows(Page::Results)[0].job_id, "J91");
    }

    #[test]
    fn distinguish_assembly_and_publication() {
        let mut data = Scene::Publication.data();
        let mut job = data.jobs.pop().unwrap();
        assert!(needs_report(&job));
        job.escrow.claim = Some(PublicationClaim {
            path: "out".into(),
            revision: "a".repeat(40),
            sha256: "a".repeat(64),
        });
        assert!(!needs_report(&job));
        job.artifact_sha256 = None;
        assert!(tracking(&job));
        job.shards.verified = 0;
        assert!(!tracking(&job));
    }
}

#[cfg(test)]
mod start_tests {
    use super::*;

    #[test]
    fn preferences_do_not_hide_an_explicit_target_or_unconfirmed_stop() {
        let mut data = Data::empty(Link::Online);
        data.proposals.push("first".into());
        assert_eq!(data.start(None, None, "results").page, Page::Results);
        assert_eq!(
            data.start(None, Some("first"), "results").page,
            Page::Review
        );
        assert_eq!(
            data.start(Some("unknown"), None, "results").page,
            Page::Missing
        );
        data.supply = Supply::Stopping;
        assert_eq!(data.start(None, None, "results").page, Page::Mac);
        data.supply = Supply::Off;
        data.link = Link::Denied;
        assert_eq!(data.start(None, None, "results").page, Page::Network);
    }
}
