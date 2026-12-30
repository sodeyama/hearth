use super::*;

fn choices() -> Vec<String> {
    vec![
        task::writer().runtime,
        format!("hearth/vllm@sha256:{}", hash(13)),
    ]
}

#[test]
fn per_offer_domains_keep_single_runtime_bytes_and_reject_ambiguous_mappings() {
    let list: Vec<_> = (0..2)
        .map(|n| offer(n).sign(&key(3 + n)).unwrap())
        .collect();
    let pins = choices();
    let single = order(&list);
    assert_eq!(serde_json::to_value(&single).unwrap()["runtime"], pins[0]);
    let mut draft = single.clone();
    draft.runtime = OrderRuntime::ByOffer(pins.clone());
    let signed = draft.clone().sign(&key(2)).unwrap();
    let vectors: Value = serde_json::from_str(include_str!("provider.json")).unwrap();
    check(&vectors, "order_by_offer", &signed, 2);
    let raw = serde_json::to_vec(&signed).unwrap();
    let owner_key = owner().key;
    assert_eq!(read::<Order>(&raw, &owner_key).as_ref(), Some(&signed));
    assert_eq!(
        serde_json::to_value(&draft).unwrap()["runtime"],
        serde_json::json!(pins)
    );
    assert_ne!(single.reference(), draft.reference());
    assert!(signed.covers(&owner(), &list));
    let mut changed = signed.clone();
    changed.body.runtime = OrderRuntime::ByOffer(vec![pins[1].clone(), pins[0].clone()]);
    assert!(!changed.authentic(&owner_key));
    changed.body = single;
    assert!(!changed.authentic(&owner_key));
    for values in [
        vec![],
        vec![pins[0].clone()],
        vec![pins[0].clone(); 2],
        vec![pins[0].clone(), "latest".into()],
        vec![pins[0].clone(); 33],
        vec![pins[0].clone(), pins[1].clone(), pins[1].clone()],
    ] {
        let mut invalid = draft.clone();
        invalid.runtime = OrderRuntime::ByOffer(values);
        assert!(!invalid.valid());
        assert_eq!(invalid.runtime_for(&draft.offers[0]), None);
    }
    let mut scoring = draft.clone();
    scoring.role = Role::Score;
    scoring.requester.member = "github:bob@home.example".into();
    scoring.requester.key = key(99).public_key();
    assert!(!scoring.valid());
    scoring.runtime = OrderRuntime::Single(pins[0].clone());
    assert!(scoring.valid());
    assert!(draft.runtime_for(&hash(99)).is_none());
    draft.offers[1] = draft.offers[0].clone();
    assert!(draft.runtime_for(&draft.offers[0]).is_none());
}

#[test]
fn a_controller_cannot_move_an_approved_runtime_to_another_offer() {
    let list: Vec<_> = (0..2)
        .map(|n| offer(n).sign(&key(3 + n)).unwrap())
        .collect();
    let pins = choices();
    let mut draft = order(&list);
    draft.runtime = OrderRuntime::ByOffer(pins.clone());
    let signed = draft.sign(&key(2)).unwrap();
    let mut grant = grant::assigned().2.body;
    grant.order = signed.body.reference();
    for i in [1, 0] {
        grant.offer = list[i].body.reference();
        for (j, pin) in pins.iter().enumerate() {
            let mut task = task::writer();
            task.runtime = pin.clone();
            grant.task = task.digest().unwrap();
            let assigned = grant.clone().sign(&key(1)).unwrap();
            let selected = assigned.linked_offer(&owner(), &signed, &list, &task);
            assert_eq!(selected, (i == j).then_some(&list[i].body));
        }
    }
}

#[test]
fn the_manifest_and_every_local_policy_must_agree_with_the_pinned_vector() {
    let pins = choices();
    let a = policy::policy();
    let mut b = a.clone();
    b.host.device = offer(1).device;
    b.host.pool = hash(55);
    b.host.enforcer = key(56).public_key();
    b.host.instance = token(57);
    b.runtime = pins[1].clone();
    let policies = [a, b];
    let (single, offers, original) = policy::approved(&policies);
    let mut draft = original.body;
    draft.runtime = OrderRuntime::ByOffer(pins.clone());
    let permission = |body: Order, job: &ApprovedJob, policies: &[Policy]| {
        body.sign(&key(2))
            .unwrap()
            .permitted(&owner(), job, &offers, Some(&token(9)), policies)
    };
    assert!(!permission(draft.clone(), &single, &policies));
    let devices: Vec<_> = offers.iter().map(|o| o.body.device.clone()).collect();
    let old = scope(&owner(), &[offer(0).device], &token(9)).unwrap();
    assert!(manifest::RAW.contains(&old));
    let new = scope(&owner(), &devices, &token(9)).unwrap();
    let raw = manifest::RAW
        .replace(&old, &new)
        .replace(&pins[0], &format!("{}\", \"{}", pins[0], pins[1]));
    let job = manifest::authorizes(&raw).unwrap();
    draft.job = job.id().into();
    draft.manifest = job.digest().into();
    let sign = |draft: &Order, which, list: &[Policy]| {
        draft
            .clone()
            .sign_for(&key(which), &job, &offers, Some(&token(9)), list)
    };
    assert_eq!(
        sign(&draft, 2, &policies),
        Some(draft.clone().sign(&key(2)).unwrap())
    );
    assert!(sign(&draft, 3, &policies).is_none());
    assert!(sign(&draft, 2, &policies[..1]).is_none());
    let mut swapped = policies.clone();
    swapped.swap(0, 1);
    assert!(sign(&draft, 2, &swapped).is_none());
    assert!(permission(draft.clone(), &job, &policies));
    assert!(!permission(draft.clone(), &job, &policies[..1]));
    draft.runtime = OrderRuntime::ByOffer(vec![pins[1].clone(), pins[0].clone()]);
    assert!(sign(&draft, 2, &policies).is_none());
    assert!(!permission(draft, &job, &policies));
}
