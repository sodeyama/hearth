use super::*;
use crate::broker::{
    admission::{after_observation, observe},
    introductions::confirmed,
};
use hearth_client::{
    invitation::Transcript,
    scoped::{Route, Willing},
};
use hearth_core::Identity;

#[derive(Clone, Copy)]
pub(super) struct Pair<'a> {
    pub home: &'a Connection,
    pub provider: &'a Connection,
}

pub(super) fn forward(db: &Connection, at: i64) -> Result<bool> {
    Ok(observe(db, at / 1000)?
        && db.execute(
            "INSERT INTO scoped_clock(slot,observed_ms) VALUES(1,?1)
          ON CONFLICT(slot) DO UPDATE SET observed_ms=excluded.observed_ms
          WHERE observed_ms<=excluded.observed_ms",
            [at],
        )? == 1)
}

fn clear(db: &Connection, w: &Willing, person: &Account) -> Result<()> {
    if require_member(db, &person.member)?.open_cases != 0
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM scoped_refusals WHERE willingness=?1)",
            [w.reference()],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(denied());
    }
    Ok(())
}

impl Broker {
    pub(super) fn paired<T>(
        &self,
        home: &Broker,
        work: impl FnOnce(Pair<'_>) -> Result<T>,
    ) -> Result<T> {
        if std::ptr::eq(self, home) {
            return self.transact(|db| {
                work(Pair {
                    home: db,
                    provider: db,
                })
            });
        }
        if self.config.domain == home.config.domain
            || self.config.data_dir.canonicalize().map_err(|_| denied())?
                == home.config.data_dir.canonicalize().map_err(|_| denied())?
        {
            return Err(denied());
        }
        if self.config.domain < home.config.domain {
            self.transact(|p| {
                home.transact(|h| {
                    work(Pair {
                        home: h,
                        provider: p,
                    })
                })
            })
        } else {
            home.transact(|h| {
                self.transact(|p| {
                    work(Pair {
                        home: h,
                        provider: p,
                    })
                })
            })
        }
    }

    pub(super) fn timed_pair<T>(
        &self,
        home: &Broker,
        mut clock: impl FnMut() -> i64,
        run: impl FnOnce(Pair<'_>, i64) -> Result<(T, i64)>,
    ) -> Result<T> {
        self.paired(home, |pair| {
            let now = clock();
            let h = pair.home;
            let p = pair.provider;
            let same = std::ptr::eq(h, p);
            let current = forward(h, now)?;
            let other = same || forward(p, now)?;
            if !current || !other {
                return Ok(Err(denied()));
            }
            let mut exit = now;
            let apply = || {
                let result = run(pair, now);
                exit = clock();
                let (output, deadline) = result?;
                if exit < now || exit >= deadline {
                    return Err(denied());
                }
                Ok(output)
            };
            let value = if same {
                after_observation(h, apply)?
            } else {
                after_observation(h, || after_observation(p, apply)?)?
            };
            if exit > now && (!forward(h, exit)? || (!same && !forward(p, exit)?)) {
                return Err(denied());
            }
            Ok(value)
        })?
    }

    pub(super) fn check_route(
        &self,
        home: &Broker,
        pair: Pair<'_>,
        job: &str,
        intro: Option<&str>,
        route: &Route,
        now: i64,
    ) -> Result<(Saved, Option<Transcript>)> {
        let w = &route.willing.body;
        let who = &w.writer;
        let local = &w.requester.guild;
        let away = &who.guild;
        let (h, p) = (pair.home, pair.provider);
        self.provisioned(p, who)?;
        self.check_operator(p, away)?;
        home.check_operator(h, local)?;
        clear(h, w, &w.requester)?;
        clear(p, w, who)?;
        if !h.query_row("SELECT EXISTS(
          SELECT 1 FROM scoped_jobs j JOIN scoped_writers w ON w.job=j.job
          WHERE j.job=?1 AND j.closed_ms IS NULL AND j.owner=?2 AND j.member_key=?3
          AND j.broker_key=?4 AND w.domain=?5 AND w.broker_key=?6 AND w.member=?7 AND w.member_key=?8)",
          params![job,w.requester.member,w.requester.key,local.key,away.domain,away.key,who.member,who.key],
          |r|r.get::<_,bool>(0))?{return Err(denied());}
        let row = saved(h, job)?.ok_or_else(denied)?;
        home.check_staging(h, &row.job)?;
        let policy = &self.config.policy;
        if row.closed.is_some()
            || row.at > w.issued
            || row.job.draft().quote.shards > policy.max_shards_per_job
            || !(policy.min_ncu_per_shard..=policy.max_ncu_per_shard)
                .contains(&row.job.draft().ncu_per_shard)
            || !self.config.approved_runtimes.contains(&w.runtime)
        {
            return Err(denied());
        }
        let transcript = match intro {
            None if local == away && std::ptr::eq(h, p) => None,
            Some(id) if local.domain != away.domain && local.key != away.key => {
                let handle = who.member.split_once('@').ok_or_else(denied)?.0;
                let worker = Identity::new(handle, &away.domain, who.key.clone());
                let when = chrono::DateTime::from_timestamp_millis(now).ok_or_else(denied)?;
                if store::is_like_a_member(h, &worker)?
                    || store::has_peer_case(h, &worker)?
                    || store::peer_record(h, &away.domain)?.standing() == Standing::Stopped
                    || store::peer_record(p, &local.domain)?.standing() == Standing::Stopped
                    || Self::waiting_for_publication(p, &local.domain, when)?
                    || store::devices::taken(h, &who.key)?
                    || home.config.peers.iter().any(|m| m.public_key == who.key)
                {
                    return Err(denied());
                }
                let at = now / 1000;
                let left = confirmed(h, id, away, at)?;
                let right = confirmed(p, id, local, at)?;
                if !route.permits(&row.job, who, Some(&right), now) {
                    return Err(denied());
                }
                Some(left)
            }
            _ => return Err(denied()),
        };
        if !route.permits(&row.job, who, transcript.as_ref(), now) {
            return Err(denied());
        }
        Ok((row, transcript))
    }

    pub fn recognizes_scoped_route(
        &self,
        home: &Broker,
        job: &str,
        intro: Option<&str>,
        route: &Route,
    ) -> bool {
        self.timed_pair(
            home,
            || Utc::now().timestamp_millis(),
            |pair, now| {
                self.check_route(home, pair, job, intro, route, now)?;
                Ok(((), route.expires()))
            },
        )
        .is_ok()
    }
}
