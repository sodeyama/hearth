use super::*;
use hearth_cli::setup::owner::Route;
use hearth_client::managed::{
    Counts,
    view::{Inspect, Readout},
};

pub(crate) struct Reading {
    pub id: String,
    pub revision: u32,
    pub counts: Counts,
    pub at: i64,
}

pub(crate) fn current(route: &Route, id: &str) -> Result<Reading, Failure> {
    let value = read::current(
        route,
        Inspect::Stop {
            request_id: id.into(),
        },
    )?;
    let Readout::Stop {
        request_id,
        revision,
        counts,
    } = value.data
    else {
        return Err(Failure::InvalidResponse);
    };
    Ok(Reading {
        id: request_id,
        revision,
        counts,
        at: value.observed_at_ms,
    })
}

impl Reading {
    pub(crate) fn lines(&self) -> Vec<String> {
        let c = &self.counts;
        let total = c.total;
        let bar = |label: &str, n: usize| {
            let blocks = 16 * n / total;
            format!(
                "{label:<22} [{}{}] {n}/{total}",
                "#".repeat(blocks),
                ".".repeat(16 - blocks)
            )
        };
        vec![
            format!("hearth   /   Stop progress   /   {}", self.id),
            format!(
                "As of {}   revision {}   read only",
                read::timestamp(self.at),
                self.revision
            ),
            String::new(),
            bar("Intake closed", c.intake_closed),
            bar("Execution confirmed", c.execution_confirmed),
            bar("Return confirmed", c.handback_confirmed),
            format!(
                "{} idle at stop   {} interruption pending   {} exit unconfirmed",
                c.idle, c.interruption_pending, c.exit_unconfirmed
            ),
            String::new(),
            "Closing intake blocks new work. It does not prove an exit.".into(),
            "Execution includes verified idle devices. Idle needs no return.".into(),
        ]
    }
}

pub(super) fn status(profile: &str, request_id: &str) -> Output {
    if !hearth_core::names::is_lower_hex(request_id, 32) {
        return Err(Failure::Input);
    }
    let v = current(&read::route(profile)?, request_id)?;
    let data = json!({"ok":true,"request_id":v.id,"as_of_ms":v.at,"revision":v.revision,
        "stop_counts":v.counts,"read_only":true});
    Ok((data, v.lines()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intake_cannot_fill_the_execution_and_return_bars() {
        let v = Reading {
            id: "31".repeat(16),
            revision: 3,
            at: 1,
            counts: Counts {
                total: 2,
                intake_closed: 2,
                execution_confirmed: 1,
                idle: 1,
                interruption_pending: 0,
                exit_unconfirmed: 1,
                handback_confirmed: 0,
            },
        };
        let lines = v.lines();
        assert!(lines[3].ends_with("[################] 2/2"));
        assert!(lines[4].ends_with("[########........] 1/2"));
        assert!(lines[5].ends_with("[................] 0/2"));
        assert!(lines[6].contains("1 exit unconfirmed"));
    }
}
