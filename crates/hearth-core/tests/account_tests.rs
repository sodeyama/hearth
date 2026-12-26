//! Accounts between two Guilds that do not trust each other (RFC-0008 §6.1).

use std::collections::BTreeMap;

use hearth_core::{
    AccountEntry, AccountError, GuildAccount, Identity, LeaseOutcome, Score, SecretKey,
    ShardReceipt, SignatureError, SignedAccount,
};

const DEBTOR: &str = "guild.debtor.example";
const CREDITOR: &str = "guild.creditor.example";

fn key(seed: u8) -> SecretKey {
    SecretKey::from_seed([seed; 32])
}

/// The broker of the Guild that owes.
fn debtor() -> SecretKey {
    key(1)
}

fn paid(ncu: f64) -> LeaseOutcome {
    LeaseOutcome::Paid { ncu }
}

fn refuted() -> LeaseOutcome {
    let score = |seed: u8| {
        let key = key(seed);
        ShardReceipt {
            lease_id: format!("score-{seed}"),
            job_id: "job".to_string(),
            shard_index: 7,
            worker: Identity::new(format!("github:{seed}"), DEBTOR, key.public_key()),
            runtime: "runtime".to_string(),
            output_sha256: "text".to_string(),
            metrics: BTreeMap::from([("pass_rate".to_string(), 0.1 + 0.2)]),
            scores: vec![Score::from([24.1, 1.0 / 3.0]), Score::from([1e-300, -0.5])],
            signature: String::new(),
        }
        .signed(&key)
    };
    LeaseOutcome::Refuted {
        scores: vec![score(8), score(9)],
        completions: vec![3, 90],
    }
}

fn unpaid() -> LeaseOutcome {
    LeaseOutcome::Unpaid {
        reason: "nobody scored it in time".to_string(),
    }
}

/// Four entries, and the account after each of them, starting with none.
fn history() -> (Vec<AccountEntry>, Vec<GuildAccount>) {
    let mut account = GuildAccount::default();
    let (mut entries, mut accounts) = (vec![], vec![account.clone()]);
    for (lease, outcome) in
        ["a", "b", "c", "d"]
            .into_iter()
            .zip([paid(0.1), refuted(), unpaid(), paid(0.2)])
    {
        entries.push(account.add(lease, outcome).unwrap());
        accounts.push(account.clone());
    }
    (entries, accounts)
}

fn sign(account: &GuildAccount, entries: &[AccountEntry]) -> SignedAccount {
    account.sign(DEBTOR, CREDITOR, entries.to_vec(), &debtor())
}

/// What the creditor makes of an account that arrives as JSON.
fn follow(known: &GuildAccount, signed: &SignedAccount) -> Result<GuildAccount, AccountError> {
    let sent = serde_json::to_string(signed).unwrap();
    let received = serde_json::from_str(&sent).unwrap();
    let key = debtor().public_key();
    let (account, entries) = known.follow(&received, DEBTOR, CREDITOR, &key)?;
    let expected = usize::try_from(account.number - known.number).unwrap();
    assert_eq!(entries.len(), expected, "only the new ones");
    Ok(account)
}

#[test]
fn a_creditor_follows_an_account_in_any_number_of_steps() {
    let (entries, accounts) = history();
    let latest = &accounts[4];
    assert_eq!((latest.number, latest.total_ncu), (4, 0.1 + 0.2));
    for (known, account) in accounts.iter().enumerate() {
        let next = follow(account, &sign(latest, &entries[known..]));
        assert_eq!(next.as_ref(), Ok(latest));
        // An account can also be signed up to an earlier entry, if there are many.
        let first = follow(&accounts[0], &sign(account, &entries[..known]));
        assert_eq!(first.as_ref(), Ok(account));
    }
}

#[test]
fn an_answer_that_arrives_twice_adds_nothing() {
    let (entries, accounts) = history();
    let answer = sign(&accounts[3], &entries[1..3]);
    let known = follow(&accounts[1], &answer).unwrap();
    assert_eq!(known, accounts[3]);
    assert_eq!(follow(&known, &answer), Ok(known.clone()));
    // Two answers cross, and the later one goes further.
    let further = sign(&accounts[4], &entries[1..]);
    assert_eq!(follow(&known, &further).as_ref(), Ok(&accounts[4]));
    let late = follow(&accounts[4], &answer);
    assert_eq!(late, Err(AccountError::Behind { ends: 3, known: 4 }));

    // A known entry cannot hide between the new ones, or stand in for them.
    let [a, _, c, d] = entries.try_into().unwrap();
    let mixed = sign(&accounts[4], &[c.clone(), a, d]);
    assert_eq!(
        follow(&accounts[2], &mixed),
        Err(AccountError::Gap { expected: 4 })
    );
    let old = sign(&accounts[4], &[c]);
    assert_eq!(follow(&known, &old), Err(AccountError::Gap { expected: 4 }));
}

#[test]
fn an_account_looks_like_the_one_in_the_rfc() {
    let mut account = GuildAccount::default();
    assert_eq!(account.digest, "0".repeat(64));
    let entry = account.add("lease", paid(0.2)).unwrap();
    let signed = serde_json::to_value(sign(&account, &[entry])).unwrap();
    let expected = serde_json::json!({
        "debtor": DEBTOR,
        "creditor": CREDITOR,
        "number": 1,
        "total_ncu": 0.2,
        "digest": account.digest,
        "entries": [{"number": 1, "lease_id": "lease", "outcome": "paid", "ncu": 0.2}],
        "signature": signed["signature"],
    });
    assert_eq!(signed, expected);
}

#[test]
fn a_debtor_cannot_take_back_what_it_has_signed() {
    let (entries, accounts) = history();
    let known = &accounts[2];

    // It leaves out what was paid, and shows an account that is shorter or as long.
    let shorter = follow(known, &sign(&accounts[1], &[]));
    assert_eq!(shorter, Err(AccountError::Behind { ends: 1, known: 2 }));
    let mut other = GuildAccount::default();
    for lease in ["a", "b"] {
        other.add(lease, unpaid()).unwrap();
    }
    assert_eq!(
        follow(known, &sign(&other, &[])),
        Err(AccountError::Rewritten)
    );
    // Going on from there does not hide it.
    let next = other.add("c", unpaid()).unwrap();
    assert_eq!(
        follow(known, &sign(&other, &[next])),
        Err(AccountError::Rewritten)
    );

    // It goes on as before, but with another total. A higher one is no gift either: what
    // was paid has to follow from the entries.
    for total_ncu in [0.2, 0.4] {
        let mut other = accounts[4].clone();
        other.total_ncu = total_ncu;
        let other = sign(&other, &entries[2..]);
        assert_eq!(follow(known, &other), Err(AccountError::Total));
    }

    assert_eq!(
        follow(known, &sign(&accounts[4], &entries[2..])).as_ref(),
        Ok(&accounts[4])
    );
}

#[test]
fn even_the_known_part_has_to_end_at_the_right_entry() {
    let (entries, accounts) = history();
    let known = &accounts[2];
    let [a, b, c, _] = &entries[..] else {
        unreachable!()
    };
    let replay = |end, batch: &[AccountEntry]| follow(known, &sign(&accounts[end], batch));
    assert!(replay(2, std::slice::from_ref(a)).is_err());
    assert!(replay(2, &[b.clone(), b.clone()]).is_err());
    assert!(replay(3, &[b.clone(), a.clone(), c.clone()]).is_err());
    assert!(replay(3, &[a.clone(), c.clone()]).is_err());
    assert_eq!(replay(2, &[]).as_ref(), Ok(known));
    assert_eq!(replay(2, &entries[..2]).as_ref(), Ok(known));
    assert_eq!(replay(3, &entries[1..3]).as_ref(), Ok(&accounts[3]));
}

#[test]
fn every_entry_has_to_be_there_once_and_in_order() {
    let (entries, accounts) = history();
    let [a, b, c, d] = &entries[..] else {
        unreachable!()
    };
    let follow = |entries: &[&AccountEntry]| {
        let entries: Vec<_> = entries.iter().copied().cloned().collect();
        follow(&accounts[0], &sign(&accounts[4], &entries))
    };
    let missing = |expected| Err(AccountError::Gap { expected });
    assert_eq!(follow(&[]), missing(1));
    assert_eq!(follow(&[a, b, c]), missing(4));
    assert_eq!(follow(&[b, c, d]), missing(1));
    assert_eq!(follow(&[a, c, d]), missing(2));
    assert_eq!(follow(&[a, b, b, c, d]), missing(3));
    assert_eq!(follow(&[a, c, b, d]), missing(2));
    assert_eq!(follow(&[a, b, c, d]).as_ref(), Ok(&accounts[4]));
}

#[test]
fn only_positive_amounts_are_paid() {
    for ncu in [0.0, -0.1, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let (_, accounts) = history();
        let mut account = accounts[1].clone();
        let refused = account.add("lease", paid(ncu));
        assert_eq!(refused, Err(AccountError::Amount(2)));
        assert_eq!(account, accounts[1]);
        // Nor does a creditor accept it from somebody who does not check that.
        let entry = AccountEntry {
            number: 2,
            lease_id: "lease".to_string(),
            outcome: paid(ncu),
        };
        let signed = sign(&accounts[2], &[entry]);
        let key = debtor().public_key();
        let followed = accounts[1].follow(&signed, DEBTOR, CREDITOR, &key);
        assert_eq!(followed, Err(AccountError::Amount(2)));
    }
    // Two amounts that are too much together.
    let mut account = GuildAccount::default();
    account.add("a", paid(f64::MAX)).unwrap();
    let refused = account.add("b", paid(f64::MAX));
    assert_eq!(refused, Err(AccountError::Amount(2)));
}

#[test]
fn nobody_else_can_change_an_account() {
    let (entries, accounts) = history();
    let honest = sign(&accounts[4], &entries);
    let follow = |change: &dyn Fn(&mut SignedAccount)| {
        let mut changed = honest.clone();
        change(&mut changed);
        follow(&accounts[0], &changed)
    };
    assert_eq!(follow(&|_| {}).as_ref(), Ok(&accounts[4]));

    // What the signature covers directly...
    let forged = Err(AccountError::Signature(SignatureError::Mismatch));
    assert_eq!(follow(&|account| account.total_ncu = 9.0), forged);
    assert_eq!(follow(&|account| account.number = 5), forged);
    let digest = &accounts[3].digest;
    assert_eq!(follow(&|account| account.digest = digest.clone()), forged);
    let by_other = accounts[4].sign(DEBTOR, CREDITOR, entries.clone(), &key(2));
    assert_eq!(follow(&|account| *account = by_other.clone()), forged);

    // ...and everything in the entries.
    let rewritten = Err(AccountError::Rewritten);
    let entry = |index: usize, change: &dyn Fn(&mut AccountEntry)| {
        follow(&|account| change(&mut account.entries[index]))
    };
    assert_eq!(entry(0, &|entry| entry.lease_id.push('x')), rewritten);
    assert_eq!(entry(0, &|entry| entry.outcome = paid(0.3)), rewritten);
    assert_eq!(entry(0, &|entry| entry.outcome = unpaid()), rewritten);
    assert_eq!(entry(2, &|entry| entry.outcome = paid(0.3)), rewritten);
    let reason = String::new();
    let other_reason = LeaseOutcome::Unpaid { reason };
    assert_eq!(
        entry(2, &|entry| entry.outcome = other_reason.clone()),
        rewritten
    );
    let evidence = |change: &dyn Fn(&mut Vec<ShardReceipt>, &mut Vec<u32>)| {
        entry(1, &|entry| {
            let LeaseOutcome::Refuted {
                scores,
                completions,
            } = &mut entry.outcome
            else {
                panic!("the second entry has evidence");
            };
            change(scores, completions);
        })
    };
    assert_eq!(evidence(&|_, _| {}).as_ref(), Ok(&accounts[4]));
    assert_eq!(evidence(&|_, completions| completions[0] = 4), rewritten);
    assert_eq!(evidence(&|scores, _| scores.truncate(1)), rewritten);
    assert_eq!(evidence(&|scores, _| scores.swap(0, 1)), rewritten);
    assert_eq!(evidence(&|scores, _| scores[1].scores.clear()), rewritten);
    assert_eq!(
        evidence(&|scores, _| scores[1].signature.clear()),
        rewritten
    );
}

#[test]
fn an_account_is_for_one_creditor() {
    let (entries, accounts) = history();
    let follow = |debtor_name: &str, creditor: &str| {
        let signed = accounts[4].sign(debtor_name, creditor, entries.clone(), &debtor());
        follow(&accounts[0], &signed)
    };
    // What the debtor owes somebody else, or somebody owes the debtor.
    for (from, to) in [
        (DEBTOR, "guild.third.example"),
        (CREDITOR, DEBTOR),
        ("guild.third.example", CREDITOR),
    ] {
        let other = AccountError::OtherGuilds {
            debtor: from.to_string(),
            creditor: to.to_string(),
        };
        assert_eq!(follow(from, to), Err(other));
    }
    assert_eq!(follow(DEBTOR, CREDITOR).as_ref(), Ok(&accounts[4]));

    // Nor can anybody write another name on it.
    let relabel = |debtor_name: &str, creditor: &str| {
        let mut signed = accounts[4].sign(debtor_name, creditor, entries.clone(), &debtor());
        signed.debtor = DEBTOR.to_string();
        signed.creditor = CREDITOR.to_string();
        self::follow(&accounts[0], &signed)
    };
    let forged = Err(AccountError::Signature(SignatureError::Mismatch));
    assert_eq!(relabel(DEBTOR, "guild.third.example"), forged);
    assert_eq!(relabel("guild.third.example", CREDITOR), forged);
    assert_eq!(relabel(DEBTOR, CREDITOR).as_ref(), Ok(&accounts[4]));
}

/// Guilds keep what others signed. If this fails, they can no longer check it.
#[test]
fn digests_do_not_change_from_one_version_to_the_next() {
    let (_, accounts) = history();
    let expected = "da90b4541c0e93fc90813cd5f89e19ac941792a7365e287b7374b41aaf772848";
    assert_eq!(accounts[4].digest, expected);
}
