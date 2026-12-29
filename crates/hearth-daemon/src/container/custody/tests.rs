use super::*;
use serde_json::{Value, json};

mod docker;
mod engine;
mod saved;
mod terminal;

pub(super) fn unit() -> Unit {
    Unit::recover(Binding::new([1; 32], [2; 32], [3; 32]).unwrap(), [4; 32]).unwrap()
}

fn live(u: &Unit) -> Value {
    json!({"id":u.id(),"image":u.image,"binding":u.binding.label(),
        "network":"none","ipc":"private","error":"","read_only":true,"privileged":false,"auto_remove":false,
        "restart":"no","restarts":0,"status":"running","running":true,"paused":false,
        "restarting":false,"dead":false,"pid":42,"code":0,"oom":false,
        "started":"2026-02-01T10:00:00.125Z","finished":"0001-01-01T00:00:00Z"})
}

pub(super) fn exited(u: &Unit) -> Value {
    let mut v = live(u);
    v["status"] = json!("exited");
    v["running"] = json!(false);
    v["pid"] = json!(0);
    v["finished"] = json!("2026-02-01T10:00:02.500Z");
    v["code"] = json!(137);
    v
}

#[test]
fn a_short_identifier_or_a_different_run_cannot_select_a_container() {
    let u = unit();
    let id = u.id();
    for bad in [
        "",
        "hearth-name",
        &id[..12],
        &"0".repeat(64),
        &"A".repeat(64),
        &format!("{id}\n{id}"),
        &format!("{id} "),
    ] {
        assert!(Unit::created(u.binding, bad.as_bytes()).is_err());
    }
    assert_eq!(
        Unit::created(u.binding, format!("{id}\n").as_bytes()).unwrap(),
        u
    );
    let bytes = serde_json::to_vec(&live(&u)).unwrap();
    for (pool, reservation, grant) in [(9, 2, 3), (1, 9, 3), (1, 2, 9)] {
        let other = Binding::new([pool; 32], [reservation; 32], [grant; 32]).unwrap();
        assert!(
            Unit::recover(other, u.fingerprint())
                .unwrap()
                .inspect(&bytes)
                .is_err()
        );
    }
    assert!(
        Unit::recover(u.binding, [5; 32])
            .unwrap()
            .inspect(&bytes)
            .is_err()
    );
    assert_eq!(u.inspect(&bytes).unwrap(), State::Running);
}

#[test]
fn an_absent_mismatched_or_ambiguous_unit_has_no_exit_evidence() {
    let u = unit();
    assert!(u.inspect(b"").is_err());
    assert!(u.inspect(&[b' '; 8193]).is_err());
    let state = |v: &Value| u.inspect(&serde_json::to_vec(v).unwrap());
    let mut inert = live(&u);
    inert["status"] = json!("created");
    inert["pid"] = json!(0);
    inert["running"] = json!(false);
    inert["started"] = inert["finished"].clone();
    assert_eq!(state(&inert).unwrap(), State::Created);
    for (k, v) in [
        ("network", json!("host")),
        ("read_only", json!(false)),
        ("privileged", json!(true)),
        ("auto_remove", json!(true)),
        ("running", json!(true)),
        ("paused", json!(true)),
        ("dead", json!(true)),
        ("restarting", json!(true)),
        ("restart", json!("always")),
        ("restarts", json!(1)),
        ("pid", json!(23)),
        ("status", json!("removing")),
        ("code", json!(-1)),
        ("error", json!("failure")),
        ("ipc", json!("host")),
        ("image", json!("custom")),
        ("finished", json!("2025-01-01T00:00:00Z")),
        ("finished", json!("2026-02-01T10:00:00.124999999Z")),
        ("binding", Value::Null),
        ("id", json!("other")),
        ("extra", json!(1)),
    ] {
        let mut bad = exited(&u);
        bad[k] = v;
        assert!(state(&bad).is_err(), "{k}");
    }
    assert_eq!(
        state(&exited(&u)).unwrap(),
        State::Exited {
            code: 137,
            oom: false
        }
    );
}
