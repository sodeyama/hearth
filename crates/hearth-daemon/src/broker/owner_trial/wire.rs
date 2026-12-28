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

pub const RUNTIME: &str = "owner-trial-fixed/v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Order {
    pub authority: Authority,
    pub job: String,
    pub runtime: String,
    pub tasks: u32,
    pub limit: u32,
    pub issued: i64,
    pub expires: i64,
    pub offers: Vec<String>,
}
impl Record for Order {
    fn payload(&self) -> SigningPayload {
        let prefix = self
            .authority
            .prefix("hearth/owner-trial/order/v1")
            .field(&self.job)
            .field(&self.runtime)
            .field(self.tasks.to_be_bytes())
            .field(self.limit.to_be_bytes())
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
            .field(
                u32::try_from(self.offers.len())
                    .unwrap_or(u32::MAX)
                    .to_be_bytes(),
            );
        self.offers.iter().fold(prefix, SigningPayload::field)
    }
    fn valid(&self) -> bool {
        self.authority.valid()
            && is_lower_hex(&self.job, 32)
            && self.runtime == RUNTIME
            && self.tasks == 4
            && (1..=2).contains(&self.offers.len())
            && (1..=self.offers.len()).contains(&(self.limit as usize))
            && self.offers.iter().all(|r| is_lower_hex(r, 64))
            && self.offers.windows(2).all(|w| w[0] != w[1])
            && span(self.issued, self.expires, 900)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub order: String,
    pub offer: String,
    pub lease: String,
    pub shard: u32,
    pub attempt: u32,
    pub reservation: String,
    pub issued: i64,
    pub expires: i64,
}
impl Record for Grant {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/owner-trial/grant/v1")
            .field(&self.order)
            .field(&self.offer)
            .field(&self.lease)
            .field(self.shard.to_be_bytes())
            .field(self.attempt.to_be_bytes())
            .field(&self.reservation)
            .field(self.issued.to_be_bytes())
            .field(self.expires.to_be_bytes())
    }
    fn valid(&self) -> bool {
        is_lower_hex(&self.order, 64)
            && is_lower_hex(&self.offer, 64)
            && is_lower_hex(&self.lease, 32)
            && is_lower_hex(&self.reservation, 32)
            && self.shard < 4
            && self.attempt > 0
            && span(self.issued, self.expires, 60)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub grant: String,
    pub output: String,
}

impl Record for Answer {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/owner-trial/result/v1")
            .field(&self.grant)
            .field(&self.output)
    }
    fn valid(&self) -> bool {
        is_lower_hex(&self.grant, 64) && is_lower_hex(&self.output, 64)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Accepted {
    pub grant: String,
    pub result: String,
    pub at: i64,
}

impl Record for Accepted {
    fn payload(&self) -> SigningPayload {
        SigningPayload::new("hearth/owner-trial/accepted/v1")
            .field(&self.grant)
            .field(&self.result)
            .field(self.at.to_be_bytes())
    }
    fn valid(&self) -> bool {
        is_lower_hex(&self.grant, 64) && is_lower_hex(&self.result, 64) && self.at > 0
    }
}

pub fn output(job: &str, shard: u32) -> String {
    sha256_hex(
        SigningPayload::new("hearth/owner-trial/output/v1")
            .field(job)
            .field(shard.to_be_bytes())
            .as_bytes(),
    )
}

#[test]
fn fixed_work_and_unique_proof_domains() {
    let [controller, member, worker] = [1, 2, 3].map(|n| SecretKey::from_seed([n; 32]));
    let order = Order {
        authority: Authority {
            guild: "home.example".into(),
            controller: controller.public_key(),
            owner: "github:actor@home.example".into(),
            member: member.public_key(),
        },
        job: id(7),
        runtime: RUNTIME.into(),
        tasks: 4,
        limit: 1,
        issued: 1,
        expires: 61,
        offers: vec!["a".repeat(64)],
    }
    .sign(&member);
    let grant = Grant {
        order: order.body.reference(),
        offer: order.body.offers[0].clone(),
        lease: id(1),
        shard: 3,
        attempt: 1,
        reservation: id(2),
        issued: 1,
        expires: 61,
    }
    .sign(&controller);
    let result = Answer {
        grant: grant.body.reference(),
        output: output(&order.body.job, 3),
    }
    .sign(&worker);
    let reply = Accepted {
        grant: grant.body.reference(),
        result: result.body.reference(),
        at: 2,
    }
    .sign(&controller);
    assert!(order.verify(&member.public_key()) && grant.verify(&controller.public_key()));
    assert!(result.verify(&worker.public_key()) && reply.verify(&controller.public_key()));
    assert_ne!(output(&order.body.job, 2), result.body.output);
    assert!(
        Signed::<Answer>::parse(
            &serde_json::to_vec(&reply).unwrap(),
            &controller.public_key()
        )
        .is_none()
    );
    let mut invalid = grant.body;
    invalid.expires = 62;
    assert!(!invalid.sign(&controller).verify(&controller.public_key()));
    let mut too_many = order.body;
    too_many.limit = 2;
    assert!(!too_many.sign(&member).verify(&member.public_key()));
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
