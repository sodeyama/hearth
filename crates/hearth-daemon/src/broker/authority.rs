use super::{
    Broker, ConfigError, Connection, GuildConfig, Mutex, OpenError, Result, conflict, invalid,
    store,
};
use crate::http::controller;
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

pub(super) struct Operator {
    _guard: Mutex<Connection>,
    file: Option<PathBuf>,
}

fn changed() -> ConfigError {
    ConfigError::Invalid("controller configuration changed, reopen and review it".into())
}

impl Broker {
    pub fn open_operator(file: &Path) -> std::result::Result<Self, OpenError> {
        let initial = GuildConfig::load(file)?;
        let resolved = initial.data_dir.canonicalize()?;
        let guard = controller::claim(&resolved)?;
        let mut config = GuildConfig::load(file)?;
        if config.data_dir.canonicalize()? != resolved {
            return Err(changed().into());
        }
        config.data_dir = resolved;
        crate::broker_key(&config.data_dir)?;
        let mut broker = Self::open(config)?;
        broker.operation = Some(Operator {
            _guard: Mutex::new(guard),
            file: Some(file.to_owned()),
        });
        Ok(broker)
    }

    pub fn open_profile_operator(mut config: GuildConfig) -> std::result::Result<Self, OpenError> {
        config.data_dir = config.data_dir.canonicalize()?;
        let guard = controller::claim(&config.data_dir)?;
        crate::broker_key(&config.data_dir)?;
        let mut broker = Self::open(config)?;
        broker.operation = Some(Operator {
            _guard: Mutex::new(guard),
            file: None,
        });
        Ok(broker)
    }

    pub(super) fn offline(&self) -> Result<Option<Connection>> {
        if self.operation.is_some() {
            return Ok(None);
        }
        Ok(Some(controller::claim(&self.config.data_dir)?))
    }

    fn audience_bytes(&self) -> Result<Vec<u8>> {
        serde_json::to_vec(&self.audience()).map_err(|_| invalid("cannot record partner list"))
    }

    pub(super) fn check_authority(&self, db: &Connection) -> Result<()> {
        if let Some(path) = self.operation.as_ref().and_then(|op| op.file.as_ref()) {
            let mut current = GuildConfig::load(path)
                .map_err(|_| invalid("cannot verify controller configuration"))?;
            current.data_dir = current.data_dir.canonicalize()?;
            let snapshot = |c: &GuildConfig| {
                serde_json::to_vec(c)
                    .map_err(|_| invalid("cannot serialize controller configuration"))
            };
            if snapshot(&current)? != snapshot(&self.config)? {
                return Err(conflict(changed().to_string()));
            }
        }
        let matches = db.query_row(
            "SELECT NOT EXISTS(
            SELECT 1 FROM controller_audience WHERE domain IS NOT ?1 OR partners IS NOT ?2)",
            rusqlite::params![self.config.domain, self.audience_bytes()?],
            |r| r.get::<_, bool>(0),
        )?;
        if !matches || !store::introductions::manual(db, &self.config)? {
            return Err(conflict(
                "start the intended controller once after an upgrade or partner change, then stop it and review again",
            ));
        }
        Ok(())
    }

    pub(super) fn first_audience(&self, db: &Connection) -> Result<()> {
        db.execute(
            "INSERT INTO controller_audience(slot,domain,partners) VALUES(1,?1,?2)
            ON CONFLICT(slot) DO NOTHING",
            rusqlite::params![self.config.domain, self.audience_bytes()?],
        )?;
        Ok(())
    }

    pub(crate) fn serving_audience(&self) -> Result<()> {
        self.transact(|db| {
            let domain = &self.config.domain;
            if !store::devices::members_home(db, domain)?
                || db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM private_home WHERE domain!=?1)",
                    [domain],
                    |r| r.get::<_, bool>(0),
                )?
                || !store::introductions::manual(db, &self.config)?
            {
                return Err(conflict("check the controller home and manual peers"));
            }
            if db.execute(
                "INSERT INTO controller_audience(slot,domain,partners) VALUES(1,?1,?2)
             ON CONFLICT(slot) DO UPDATE SET domain=excluded.domain,partners=excluded.partners
             WHERE domain IS NULL OR domain=excluded.domain",
                rusqlite::params![domain, self.audience_bytes()?],
            )? != 1
            {
                return Err(conflict("this database belongs to a different controller"));
            }
            Ok(())
        })
    }
}
