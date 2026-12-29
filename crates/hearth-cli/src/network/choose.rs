use super::*;
use crate::draft::{exclusive, limited};
use hearth_client::{
    document::Record,
    managed::{Account, ScopeDraft},
};
use std::{
    fmt::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Args)]
pub(super) struct Options {
    #[arg(
        long,
        help = "v1alpha2 template with an explicit assignment mode and no writers or device scope."
    )]
    template: PathBuf,
    #[arg(
        long,
        required = true,
        help = "Recheck this exact visible slot. Repeat for up to 32 distinct members. Only the member pins enter the draft."
    )]
    slot: Vec<String>,
    #[arg(
        long,
        help = "New private unsigned TOML file. Never submitted or signed."
    )]
    out: PathBuf,
}

fn compose(
    template: &str,
    viewer: &Account,
    writers: &[Account],
) -> Result<(String, ScopeDraft), Failure> {
    if !(1..=32).contains(&writers.len()) || !writers.iter().all(Account::valid) {
        return Err(Failure::Input);
    }
    let mut raw = template.to_owned();
    for a in writers {
        writeln!(raw,"\n[[scheduling.assignment.writers]]\nguild = {{ domain = '{}', key = '{}' }}\nmember = '{}'\nkey = '{}'",
            a.guild.domain,a.guild.key,a.member,a.key).map_err(|_|Failure::Input)?;
    }
    let draft = ScopeDraft::preview(&raw, viewer).ok_or(Failure::Input)?;
    if draft.assignment.writers != writers {
        return Err(Failure::Input);
    }
    Ok((raw, draft))
}

pub(crate) fn save(
    route: &Route,
    template: &Path,
    out: &Path,
    selection: &[(&Snapshot, &Entry)],
) -> Result<ScopeDraft, Failure> {
    let template = limited(template, 65536)?;
    let writers: Vec<_> = selection
        .iter()
        .map(|(_, entry)| entry.owner.clone())
        .collect();
    let (raw, draft) = with_client(route, |client, _| {
        compose(&template, client.account(), &writers)
    })?;
    for (page, entry) in selection {
        if page.current().is_none() || !page.page.rows.contains(entry) {
            return Err(Failure::Unavailable);
        }
    }
    exclusive(out, raw.as_bytes()).map_err(|_| Failure::Unavailable)?;
    Ok(draft)
}

impl Options {
    pub(super) fn run(self, route: &Route) -> Output {
        if !(1..=32).contains(&self.slot.len())
            || self
                .slot
                .iter()
                .enumerate()
                .any(|(i, s)| self.slot[..i].contains(s))
        {
            return Err(Failure::Input);
        }
        let mut snapshots = Vec::new();
        for slot in self.slot {
            let page = observe(route, Selection::Exact { slot })?;
            if page.page.rows.len() != 1 {
                return Err(Failure::Unavailable);
            }
            snapshots.push(page);
        }
        let selection: Vec<_> = snapshots.iter().map(|s| (s, &s.page.rows[0])).collect();
        let draft = save(route, &self.template, &self.out, &selection)?;
        let tag = draft.review.reference();
        let lines = vec![
            format!(
                "Unsigned draft   {}   {} member(s)",
                draft.review.job,
                selection.len()
            ),
            "Only member pins were copied. Verify every key through a trusted channel.".into(),
            "Use hearth scope plan to review the whole file. No reservation or submission.".into(),
        ];
        Ok((
            json!({"ok":true,"reference":tag,"draft":draft,"state":"unsigned",
            "submitted":false,"reserved":false,"live_eligibility_checked":false}),
            lines,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_client::introduction::Guild;
    use hearth_core::SecretKey;

    fn member(handle: &str, key: u8) -> Account {
        Account {
            member: format!("github:{handle}@home.example"),
            key: SecretKey::from_seed([key; 32]).public_key(),
            guild: Guild {
                domain: "home.example".into(),
                key: SecretKey::from_seed([1; 32]).public_key(),
            },
        }
    }

    #[test]
    fn the_template_cannot_supply_extra_writers_or_an_implicit_mode() {
        let who = member("alice", 2);
        let people = [member("bob", 3), member("chris", 4)];
        let sample = include_str!("../../../hearth-client/src/managed/tests/owner.toml");
        let (prefix, _) = sample.split_once("[scheduling.assignment]").unwrap();
        let named = format!("{prefix}[scheduling.assignment]\nmode='named'");
        let automatic = named.replace("named", "automatic");
        let (raw, one) = compose(&named, &who, &people[..1]).unwrap();
        assert!(raw.starts_with(&named));
        assert_eq!(one.assignment.writers, people[..1]);
        assert!(compose(&named, &who, &people).is_err());
        assert!(compose(sample, &who, &people).is_err());
        assert!(compose(prefix, &who, &people).is_err());
        let (text, draft) = compose(&automatic, &who, &people).unwrap();
        assert_eq!(draft.assignment.writers, people);
        assert!(compose(&text, &who, &[member("extra", 5)]).is_err());
        assert!(compose(&automatic, &who, &[]).is_err());
    }
}
