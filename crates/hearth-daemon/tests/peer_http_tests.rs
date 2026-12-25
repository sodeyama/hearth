//! Only the peer that got a lease may use it (RFC-0008 §4.4).

mod home;
mod wire;

use home::*;
use wire::*;

#[tokio::test]
async fn the_broker_only_signs_for_a_request_it_checked() {
    let home = guild_with(4, |config| config.policy.max_output_bytes = 64);
    let server = start(&home).await;
    let path = "/v1/leases";
    let mut bad = serde_json::to_value(ask_for(&bob(), vec![])).unwrap();
    for nested in [false, true] {
        let mut body = bad.clone();
        let here = if nested {
            &mut body["worker"]
        } else {
            &mut body
        };
        here["guild_domain"] = THIRD.into();
        let message = ask("POST", path, &serde_json::to_vec(&body).unwrap());
        let reason = server.send(&message, 400, true).await;
        assert!(reason.contains("unknown field"), "{reason}");
    }
    bad["rules"] = 0.into();
    let mut altered = ask("POST", path, &serde_json::to_vec(&bad).unwrap());
    server.send(&altered, 422, true).await;
    *altered.bytes.last_mut().unwrap() = b' ';
    server.send(&altered, 401, false).await;

    // A broken body that fits gets a signed explanation. Over the limit,
    // the broker cannot have checked what the sender signed.
    let mut json = vec![b' '; 2 * 1024 * 1024 + 1];
    for path in [path, "/v1/leases/any/receipt"] {
        server
            .send(&ask("POST", path, &json[..json.len() - 1]), 400, true)
            .await;
        server.send(&ask("POST", path, &json), 413, false).await;
    }
    json.truncate(65);
    let output = "/v1/leases/any/output";
    server
        .send(&ask("PUT", output, &json[..64]), 404, true)
        .await;
    server.send(&ask("PUT", output, &json), 413, false).await;
    for (method, path) in [
        ("POST", "/v1/leases/any/renew"),
        ("POST", "/v1/leases/any/release"),
        ("GET", output),
    ] {
        server.send(&ask(method, path, b""), 404, true).await;
        server.send(&ask(method, path, b"x"), 413, false).await;
    }
}

#[tokio::test]
async fn even_an_internal_error_has_a_signature() {
    let home = guild(4);
    let server = start(&home).await;
    let message = ask(
        "POST",
        "/v1/leases",
        &serde_json::to_vec(&ask_for(&bob(), vec![])).unwrap(),
    );
    let db = home.db();
    db.execute_batch(
        "CREATE TRIGGER fail BEFORE INSERT ON requests
                      BEGIN SELECT RAISE(FAIL, 'busy'); END",
    )
    .unwrap();
    server.send(&message, 500, true).await;
    db.execute_batch("DROP TRIGGER fail").unwrap();
    server.send(&message, 204, true).await;
}
