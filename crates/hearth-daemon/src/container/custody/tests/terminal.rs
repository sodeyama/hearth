use super::*;

fn raw(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

#[test]
fn a_signal_or_client_exit_cannot_substitute_for_confirmed_unit_exit() {
    let u = unit();
    let valid = raw(&exited(&u));
    let running = raw(&live(&u));
    for bad in [running.as_slice(), b"", b"null"] {
        assert!(u.corroborate(bad, b"137", &valid).is_err());
        assert!(u.corroborate(&valid, b"137", bad).is_err());
    }
    for reply in [
        "",
        "0",
        "-9",
        "signal 9",
        "0137",
        "137\r\n",
        "137\n137\n",
        " 137",
        "137\n\n",
    ] {
        assert!(u.corroborate(&valid, reply.as_bytes(), &valid).is_err());
    }
    let record = u.corroborate(&valid, b"137\n", &valid).unwrap();
    assert_eq!(record.unit(), u.id());
    assert_eq!(
        record.status(),
        State::Exited {
            code: 137,
            oom: false
        }
    );
    for (key, value) in [
        ("started", json!("2026-02-01T10:00:00.125000001Z")),
        ("finished", json!("2026-02-01T10:00:02.500000001Z")),
        ("oom", json!(true)),
    ] {
        let mut other = exited(&u);
        other[key] = value;
        let bytes = raw(&other);
        assert!(u.corroborate(&valid, b"137", &bytes).is_err());
        let changed = u.corroborate(&bytes, b"137", &bytes).unwrap();
        assert_ne!(changed.fingerprint(), record.fingerprint());
    }
    let mut complete = exited(&u);
    complete["code"] = json!(0);
    let bytes = raw(&complete);
    let success = u.corroborate(&bytes, b"0", &bytes).unwrap();
    assert_ne!(success.fingerprint(), record.fingerprint());
    assert_eq!(
        record.fingerprint(),
        u.corroborate(&valid, b"137", &valid).unwrap().fingerprint()
    );
}

#[test]
fn a_remove_acknowledgement_must_name_the_same_full_execution_identity() {
    let u = unit();
    let bytes = raw(&exited(&u));
    let record = u.corroborate(&bytes, b"137", &bytes).unwrap();
    let id = u.id();
    let reply = format!("{id}\n");
    for other in [
        Unit::recover(u.binding, [9; 32]).unwrap(),
        Unit::recover(Binding::new([1; 32], [9; 32], [3; 32]).unwrap(), u.id).unwrap(),
    ] {
        assert!(record.check_removal(&other, reply.as_bytes()).is_err());
    }
    for wrong in [
        "",
        "hearth-name",
        &id[..12],
        &"f".repeat(64),
        &format!("{id}\n{id}"),
    ] {
        assert!(record.check_removal(&u, wrong.as_bytes()).is_err());
    }
    record.check_removal(&u, reply.as_bytes()).unwrap();
}
