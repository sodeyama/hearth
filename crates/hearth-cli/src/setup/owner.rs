use super::{
    error::{Fault, Result},
    roots,
    schema::Role,
    store,
};
use hearth_client::{Credentials, control::OwnerClient};
use hearth_core::Identity;
use std::path::PathBuf;

mod history;
mod labels;
pub mod proposal;
pub use labels::{Labels, valid_label};
mod request;
pub use history::Stop;
pub use request::{Delivery, Failure};

#[derive(Clone, PartialEq, Eq)]
pub struct Route {
    pub name: String,
    installation: String,
    revision: u32,
    pub url: String,
    pub identity: PathBuf,
    pub owner: Identity,
    pin: String,
}

impl Route {
    pub fn open(name: &str, expected: Option<&str>) -> Result<(Self, OwnerClient)> {
        let s = store::Store::open(&store::home()?, false)?;
        let (route, key) = Self::configured(&s.conn, &s.root, name)?;
        if expected.is_some_and(|s| s != route.owner.canonical_id()) {
            return Err(Fault::Conflict);
        }
        let client =
            OwnerClient::new(&route.url, &route.pin, key).map_err(|_| Fault::Input("console"))?;
        Ok((route, client))
    }

    fn configured(
        db: &rusqlite::Connection,
        root: &std::path::Path,
        name: &str,
    ) -> Result<(Self, Credentials)> {
        let installation =
            db.query_row("SELECT id FROM installation WHERE slot=1", [], |r| r.get(0))?;
        let (revision, p) = store::load(db, name, None)?;
        if revision == 0 || !p.roles.contains(&Role::Console) {
            return Err(Fault::Unavailable);
        }
        roots::isolated(db, root, name, &p)?;
        let p = p.resolved(&roots::base(root, name))?;
        let url = p
            .get("console.broker")
            .as_str()
            .ok_or(Fault::Unavailable)?
            .to_owned();
        let pin = p
            .get("console.broker_key")
            .as_str()
            .ok_or(Fault::Input("console.broker_key"))?
            .to_owned();
        let identity = PathBuf::from(
            p.get("console.identity")
                .as_str()
                .ok_or(Fault::Unavailable)?,
        );
        let key = Credentials::load(&identity).map_err(|_| Fault::Unavailable)?;
        let owner = key.identity.clone();
        let route = Self {
            name: name.into(),
            installation,
            revision,
            url,
            identity,
            owner,
            pin,
        };
        Ok((route, key))
    }

    pub fn matches_host(&self, pin: &hearth_client::managed::Host) -> bool {
        pin.valid()
            && self.owner.public_key == pin.owner.key
            && self.owner.canonical_id() == pin.owner.member
            && self.owner.guild_domain == pin.owner.guild.domain
            && self.pin == pin.owner.guild.key
    }

    pub fn current(name: &str) -> Option<(Self, OwnerClient)> {
        Self::open(name, None).ok()
    }
}
