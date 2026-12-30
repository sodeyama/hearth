use super::*;
use hearth_client::{
    device::Device as Registered,
    document::Signed,
    managed::{Accepted, Handback, OwnerRun, StartReport, Surrender, WritingProof},
};
use std::io::{self, BufRead, Read, Write};

const LIMIT: u64 = 2 * 1024 * 1024;

fn isolated() {
    assert_eq!(
        std::env::var("HEARTH_TEST_PAIR").as_deref(),
        Ok("private-stdio")
    );
}

fn transmit<T: Serialize>(message: &T) {
    let payload = serde_json::to_string(message).unwrap();
    assert!(payload.len() <= LIMIT as usize);
    let mut out = io::stdout().lock();
    writeln!(out, "\nHEARTH-PAIR {payload}").unwrap();
    out.flush().unwrap();
}

pub(super) fn receive<T: serde::de::DeserializeOwned>() -> T {
    let mut bytes = Vec::new();
    let read = io::stdin()
        .lock()
        .take(LIMIT + 2)
        .read_until(b'\n', &mut bytes)
        .unwrap();
    assert!((2..=LIMIT as usize + 1).contains(&read));
    assert_eq!(bytes.pop(), Some(b'\n'));
    serde_json::from_slice(&bytes).unwrap()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Setup {
    plan: OwnerPlan,
    policy: Policy,
    proof: Registration,
    enrolled: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    Current,
    Admit,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    step: Step,
    grant: String,
    turn: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Submitted {
    proof: WritingProof,
    bytes: Vec<u8>,
    metrics: std::collections::BTreeMap<String, f64>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Finish {
    Completed(Box<Submitted>),
    Interrupted(Box<(Signed<Handback>, Signed<Surrender>)>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Normal,
    Late,
    Invalid,
    Missing,
}

fn scenario() -> Case {
    match std::env::var("HEARTH_PAIR_CASE").as_deref() {
        Ok("normal") => Case::Normal,
        Ok("late") => Case::Late,
        Ok("invalid") => Case::Invalid,
        Ok("missing") => Case::Missing,
        _ => panic!("expected a paired trial scenario"),
    }
}

#[cfg(target_os = "macos")]
mod controller;
#[cfg(target_os = "linux")]
mod writer;
