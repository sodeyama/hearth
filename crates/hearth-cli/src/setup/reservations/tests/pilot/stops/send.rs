mod mixed;
mod recovery;
use super::*;
use hearth_client::managed::Surrender;

impl Trial {
    async fn intake(&self) {
        let node = &self.lab.nodes[0];
        let reporter = Reporter::new(&self.url, &node.proof.pairing, key(node.n + 50)).unwrap();
        let question = reporter.report(2, 0).await.unwrap();
        assert_eq!(question.stop_revision, self.events.len() as u32);
        reporter
            .report_with(3, question.stop_revision, question.challenge.as_deref())
            .await
            .unwrap();
    }

    fn surrender(&self) {
        let value = Surrender {
            grant: self.handback.body.grant.clone(),
            handback: self.handback.body.reference(),
            issued: now(),
        }
        .sign(&key(11))
        .unwrap();
        assert!(
            self.lab
                .home
                .reconcile_own(&self.handback, Some(&value))
                .unwrap()
        );
    }

    fn check(&self, i: usize, intake: usize, returned: usize) {
        let pin = &self.lab.nodes[0].consent.host;
        let request = &self.events[i].0.barrier().request;
        let (_, seen) = self
            .lab
            .home
            .managed_stop_counts(&pin.owner, request)
            .unwrap();
        assert_eq!(
            (
                seen.total,
                seen.intake_closed,
                seen.execution_confirmed,
                seen.handback_confirmed
            ),
            (2, intake, returned, returned)
        );
    }

    fn send(&self) -> Result<Option<bool>> {
        let node = &self.lab.nodes[0];
        self.book
            .forward_stop(&node.local, &self.lab.home, &node.consent.host)
    }
}

#[tokio::test]
async fn either_missing_home_record_keeps_the_same_original_proof_pending() {
    for first in [false, true] {
        let t = Trial::new(1).await;
        assert!(t.save(0, &t.events[0].1).unwrap());
        if first {
            t.intake().await;
        } else {
            t.surrender();
        }
        assert!(t.send().is_err());
        t.check(0, usize::from(first), 0);
        if first {
            t.surrender();
        } else {
            t.intake().await;
        }
        assert_eq!(t.send(), Ok(Some(true)));
        t.check(0, 1, 1);
        assert_eq!(t.send(), Ok(None));
        assert!(!t.save(0, &t.events[0].1).unwrap());
        assert_eq!(t.send(), Ok(None));
        t.close().await;
    }
}

#[tokio::test]
async fn a_lost_home_ack_is_recovered_without_claiming_a_second_exit() {
    let t = Trial::new(1).await;
    let node = &t.lab.nodes[0];
    let host = &node.consent.host;
    let other = Pilot::open(1).await;
    assert!(t.save(0, &t.events[0].1).unwrap());
    t.intake().await;
    t.surrender();
    assert!(t.book.forward_stop(&node.local, &other.home, host).is_err());
    assert!(
        t.book
            .forward_stop(&t.lab.nodes[1].local, &t.lab.home, host)
            .is_err()
    );
    let mut replacement = host.clone();
    replacement.device.target.generation += 1;
    assert_eq!(
        t.book.forward_stop(&node.local, &t.lab.home, &replacement),
        Ok(None)
    );
    t.check(0, 1, 0);
    t.book
        .db
        .execute_batch(
            "CREATE TRIGGER lost BEFORE UPDATE OF sent ON stop_outbox
        BEGIN SELECT RAISE(ABORT,'lost reply'); END;",
        )
        .unwrap();
    assert!(t.send().is_err());
    t.check(0, 1, 1);
    t.book.db.execute_batch("DROP TRIGGER lost").unwrap();
    let b = Book::open(&node.local).unwrap();
    let h = Broker::open(t.lab.home.config().clone())
        .unwrap()
        .with_device_control()
        .unwrap();
    assert_eq!(b.forward_stop(&node.local, &h, host), Ok(Some(false)));
    assert_eq!(t.send(), Ok(None));
    t.check(0, 1, 1);
    t.close().await;
}
