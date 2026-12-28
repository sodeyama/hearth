use hearth_client::auth::sha256_hex;
use hearth_client::device::Target;
use hearth_core::names::{is_guild_domain, is_handle, is_lower_hex};
use hearth_core::{SecretKey, SigningPayload, validate_public_key, verify_signature};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub const LIMIT: usize = 16 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Signed<T> {
    pub version: u32,
    pub body: T,
    pub signature: String,
}

pub trait Record: Sized + Serialize + DeserializeOwned {
    fn payload(&self) -> SigningPayload;
    fn valid(&self) -> bool;

    fn sign(self, key: &SecretKey) -> Signed<Self> {
        let signature = key.sign(&self.payload());
        Signed {
            version: 1,
            body: self,
            signature,
        }
    }
    fn reference(&self) -> String {
        sha256_hex(self.payload().as_bytes())
    }
}

impl<T: Record> Signed<T> {
    pub fn verify(&self, signer: &str) -> bool {
        self.version == 1
            && self.body.valid()
            && verify_signature(signer, &self.body.payload(), &self.signature).is_ok()
    }
    pub fn parse(bytes: &[u8], signer: &str) -> Option<Self> {
        if bytes.len() > LIMIT {
            return None;
        }
        let doc: Self = serde_json::from_slice(bytes).ok()?;
        doc.verify(signer).then_some(doc)
    }
}

pub fn span(begin: i64, end: i64, limit: i64) -> bool {
    begin > 0
        && end
            .checked_sub(begin)
            .is_some_and(|elapsed| (1..=limit).contains(&elapsed))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Authority {
    pub guild: String,
    pub controller: String,
    pub owner: String,
    pub member: String,
}

impl Authority {
    fn valid(&self) -> bool {
        is_guild_domain(&self.guild)
            && self
                .owner
                .rsplit_once('@')
                .is_some_and(|(id, domain)| is_handle(id) && domain == self.guild)
            && self.member != self.controller
            && validate_public_key(&self.controller).is_ok()
            && validate_public_key(&self.member).is_ok()
    }
    fn prefix(&self, domain: &str) -> SigningPayload {
        SigningPayload::new(domain)
            .field(&self.guild)
            .field(&self.controller)
            .field(&self.owner)
            .field(&self.member)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub authority: Authority,
    pub target: Target,
    pub fingerprint: String,
    pub execution: String,
    pub instance: String,
    pub stop: u32,
    pub barrier: u32,
    pub consent: u32,
    pub id: String,
    pub issued: i64,
    pub expires: i64,
}

impl Record for Offer {
    fn payload(&self) -> SigningPayload {
        self.authority
            .prefix("hearth/owner-trial/offer/v1")
            .field(&self.target.id)
            .field(self.target.generation.to_be_bytes())
            .field(&self.fingerprint)
            .field(&self.execution)
            .field(&self.instance)
            .field(self.stop.to_be_bytes())
            .field(self.barrier.to_be_bytes())
            .field(self.consent.to_be_bytes())
            .field(&self.id)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
    fn valid(&self) -> bool {
        self.authority.valid()
            && self.target.valid()
            && self.consent > 0
            && is_lower_hex(&self.id, 32)
            && is_lower_hex(&self.fingerprint, 64)
            && is_lower_hex(&self.instance, 32)
            && validate_public_key(&self.execution).is_ok()
            && self.execution != self.authority.controller
            && self.execution != self.authority.member
            && span(self.issued, self.expires, 900)
    }
}

pub fn id(seed: u32) -> String {
    format!("{seed:032x}")
}

#[test]
fn strict_signed_records_use_the_execution_key() {
    let member = SecretKey::from_seed([6; 32]);
    let worker = SecretKey::from_seed([7; 32]);
    let key = worker.public_key();
    let offer = Offer {
        authority: Authority {
            guild: "home.example".into(),
            owner: "github:member@home.example".into(),
            member: member.public_key(),
            controller: SecretKey::from_seed([8; 32]).public_key(),
        },
        target: Target {
            id: id(1),
            generation: 1,
        },
        fingerprint: "a".repeat(64),
        execution: key.clone(),
        instance: id(2),
        stop: 0,
        barrier: 0,
        consent: 1,
        id: id(3),
        issued: 5,
        expires: 905,
    }
    .sign(&worker);
    assert!(offer.verify(&key));
    assert!(!offer.verify(&member.public_key()));
    let doc = serde_json::to_string(&offer).unwrap();
    let parse = |s: &str| Signed::<Offer>::parse(s.as_bytes(), &key);
    assert_eq!(parse(&doc), Some(offer.clone()));
    for bad in [
        doc.replace("\"version\":1", "\"version\":2"),
        doc.replace("\"consent\":1", "\"consent\":1,\"consent\":1"),
        doc.replace("\"consent\":1", "\"extra\":0,\"consent\":1"),
        doc.replace("\"stop\":0", "\"stop\":1"),
        format!("{doc}{}", " ".repeat(LIMIT)),
    ] {
        assert!(parse(&bad).is_none());
    }
    let mut older = offer.body.clone();
    older.target.generation += 1;
    assert_ne!(older.reference(), offer.body.reference());
    older.expires += 1;
    assert!(!older.sign(&worker).verify(&key));
    assert!(!span(1, i64::MIN, 900));
}
