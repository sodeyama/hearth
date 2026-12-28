use crate::setup::{
    error::{Fault, Result},
    operation, private, roots,
    schema::Role,
    store::{self, Store},
};
use hearth_client::{
    ClientError,
    control::{Viewer, endpoint},
    display::{Observation, Proof},
};
use hearth_core::{SecretKey, names::is_lower_hex};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(PartialEq, Eq)]
struct Destination {
    name: String,
    install: String,
    url: String,
    pin: String,
    root: PathBuf,
}

impl Destination {
    fn profile(name: &str) -> Result<Self> {
        let s = Store::open(&store::home()?, false)?;
        let (_, p) = operation::current(&s, name)?;
        roots::isolated(&s.conn, &s.root, name, &p)?;
        if p.roles.len() != 1
            || !p.roles.contains(&Role::Console)
            || p.get("console.identity").is_string()
            || p.get("console.inbox").is_string()
        {
            return Err(Fault::Unavailable);
        }
        let url = p
            .get("console.broker")
            .as_str()
            .filter(|s| endpoint(s))
            .ok_or(Fault::Input("console.broker"))?
            .into();
        let pin = p
            .get("console.broker_key")
            .as_str()
            .ok_or(Fault::Input("console.broker_key"))?
            .into();
        Ok(Self {
            name: name.into(),
            install: s.installation,
            root: s.root,
            url,
            pin,
        })
    }
    fn file(&self, id: &str) -> Result<PathBuf> {
        if !is_lower_hex(id, 32) {
            return Err(Fault::Input("display"));
        }
        Ok(self.root.join(format!("display-{id}.key")))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    profile: String,
    installation: String,
    url: String,
    proof: Proof,
    secret: String,
}

pub fn prepare(name: &str, owner: &str, at: i64) -> Result<Proof> {
    let dest = Destination::profile(name)?;
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).map_err(|_| Fault::Unavailable)?;
    let key = SecretKey::from_seed(seed);
    let proof =
        Proof::issue(owner, &dest.pin, store::id()?, &key, at).ok_or(Fault::Input("owner"))?;
    let path = dest.file(&proof.id)?;
    private::create(
        &path,
        &Saved {
            profile: name.into(),
            installation: dest.install,
            url: dest.url,
            proof: proof.clone(),
            secret: key.to_secret_hex(),
        },
    )?;
    Ok(proof)
}

pub async fn read(name: &str, id: &str) -> Result<Observation> {
    read_live(name, id)
        .await?
        .finish()
        .map_err(|_| Fault::InvalidResponse)
}

pub async fn read_live(name: &str, id: &str) -> Result<hearth_client::control::LiveDisplay> {
    let d = Destination::profile(name)?;
    let saved: Saved = private::read(&d.file(id)?, 16 * 1024)?;
    if saved.profile != name
        || saved.url != d.url
        || saved.installation != d.install
        || saved.proof.id != id
        || saved.proof.broker_key != d.pin
    {
        return Err(Fault::Conflict);
    }
    let key = SecretKey::from_secret_hex(&saved.secret).map_err(|_| Fault::Unavailable)?;
    let view = Viewer::new(&d.url, saved.proof, key).map_err(|_| Fault::Unavailable)?;
    let current = view.read_live().await.map_err(|e| match e {
        ClientError::Refused { .. } => Fault::Unavailable,
        ClientError::InvalidAnswer(_) => Fault::InvalidResponse,
        _ => Fault::Offline,
    })?;
    if Destination::profile(name)? != d {
        return Err(Fault::Conflict);
    }
    Ok(current)
}
