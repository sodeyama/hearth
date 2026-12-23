//! Tests for Ed25519 keys, payload framing, and signatures.

use hearth_core::{SecretKey, SignatureError, SigningPayload, verify_signature};

#[test]
fn payload_fields_cannot_run_into_each_other() {
    let split = |a: &str, b: &str| SigningPayload::new("test").field(a).field(b);
    assert_ne!(split("ab", "c"), split("a", "bc"));
    assert_ne!(
        SigningPayload::new("t").field("x"),
        SigningPayload::new("tx")
    );
}

#[test]
fn signatures_bind_the_key_and_the_payload() {
    let key = SecretKey::from_seed([7; 32]);
    let payload = SigningPayload::new("test").field("hello");
    let signature = key.sign(&payload);
    assert_eq!(
        verify_signature(&key.public_key(), &payload, &signature),
        Ok(())
    );

    let other_domain = SigningPayload::new("other").field("hello");
    assert_eq!(
        verify_signature(&key.public_key(), &other_domain, &signature),
        Err(SignatureError::Mismatch)
    );
    let other_key = SecretKey::from_seed([8; 32]).public_key();
    assert_eq!(
        verify_signature(&other_key, &payload, &signature),
        Err(SignatureError::Mismatch)
    );
}

#[test]
fn secret_keys_survive_export_and_stay_out_of_debug_output() {
    let key = SecretKey::from_seed([7; 32]);
    let secret = key.to_secret_hex();
    let restored = SecretKey::from_secret_hex(&secret).unwrap();
    assert_eq!(restored.public_key(), key.public_key());
    assert!(!format!("{key:?}").contains(&secret));
}
