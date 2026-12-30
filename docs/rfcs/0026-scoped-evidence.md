# RFC-0026 — Checking scoped work and independent scores

- **Status** Evidence specification and isolated replay trial.
- **Requires** [RFC-0025](0025-scoped-budget.md), [RFC-0024](0024-scoped-selection.md), [RFC-0020](0020-managed-assignments.md), [RFC-0008](0008-work-between-guilds.md) and [RFC-0006](0006-likelihood-audits.md).
- **Scope** Validate a fixed experiment and its results offline. No change to admission, execution, legacy receipts or real balances.

## 1. Authority and trust

Two approvals, an invitation or an inventory entry cannot attest to a
computation. A stored choice and quote are only the input to a separate
decision. Retain the original requester signatures, operator keys,
member decisions, machine registration and enforcer evidence. Never
interpret an existing RFC-0024 dry choice as a start. The trial checks
supplied evidence in disposable stores. It has no production issuer.
A successful replay confers no right to run a model, claim income,
send a result or change a real account.

A working operator can lie about a local observation. Its signed
statement gives the requester an accountable origin. Only the working
operator has the machine proof. The receiving operator checks the
member, original file, experiment range, addresses, runtime, amounts,
sample, answer bytes and independent votes. A displayed alias or a
matching output digest by itself cannot establish any of these.
Every decision below is conditional on a verified, current caller. A
broker must never expose a machine ID, reservation ID, enforcer key,
execution key or a digest identifying a physical device to a peer.

Before any live launch a reviewed binding to the two account histories,
stop protocol and a separately authorized runnable assignment is required.
Continue to reject all such requests in the dry queue. Use independently
generated test identities and explicit rehearsal consent for replay.

## 2. One task definition

Use the verified RFC-0023 file byte for byte. Compute the same model
digest, result rules, task references and role-specific result commitment
as RFC-0020. Keep task validation distinct from a decision to run it.

- The logical slot is the choice's lease ID. Check the selected job and
  shard, the exact manifest digest, writer and chosen runtime. Derive
  the nonempty range with checked arithmetic and cap it at the dataset
  length. Use the signed dataset digest and model URI and revision.
- The writer's task has no prior output or sample. Use the reviewed
  writer price. For a score use the accepted bytes' digest and the exact
  ordered sample with its actual price under RFC-0025. Use pricing
  version 1, likelihood verification and an approved pinned runtime.
  A score of a different attempt, output or sample is unrelated.
- Parse the entire output with the ordinary shard encoder. Require
  exactly the expected completions and recompute metrics using the
  authorized dataset answers where applicable. Reject unknown fields,
  extra or missing lines, a changed prompt range, nonfinite values,
  wrong or reordered positions and any different metric bit pattern.
  Enforce the transport limit before parsing.
- After accepting a checked output, the home broker makes one
  unpredictable RFC-0006 draw. Save it atomically with the exact answer.
  Reopen by verifying the saved positions against the original bytes
  and token bounds. Never redraw on retry or reveal positions before
  acceptance. A verifier may check that a sample was possible. That
  check alone cannot establish who selected the sample or its randomness.

## 3. Authenticated replay

Use the field encoding and signature envelope of RFC-0024. All records
below have the strict version-1 namespace `hearth/scoped/replay/TYPE/v1`.
Use signed 64-bit UTC milliseconds for time, positive 32-bit counts and
positions starting at zero. Monetary quantities use the exact binary64
bits. Use fresh opaque 128-bit IDs in lower-case hex for observations
and score slots. Check independent pins before signatures.

1. **Rehearsal.** A requester signs a `rehearsal` for one commitment:
   commitment reference, rehearsal ID, issue, expiry. Check the whole
   historical stage, link, both authorities, bid, choice, terms and
   original commitment at their actual times. Require a nonempty
   interval inside the pledge, starting no earlier than commitment.
   The rehearsal can only authorize checking a separate record.
2. **Private proof.** For the provider, require its original enrollment
   and permit evidence. In this trial a reconstruction has one signed
   RFC-0020 grant with the rehearsal reference as order, original
   private offer reference, exact lease, shard, attempt, task digest,
   reservation ID and an interval inside the rehearsal. A permit and
   four signed events must verify in sequence, including barriers.
   Verify the enforcer's finished handback for that exact reservation
   and digest between finish and release and the execution key's
   delivery of the checked bytes. Reject a prior stop, no-start,
   abandoned or unconfirmed attempt. Never make such a grant usable
   in the existing worker. Never sign a provider record from the
   public fields without verifying the private evidence.
3. **Public testimony.** A `written` statement names the rehearsal,
   task and result references, SHA-256 of the exact answer, byte
   count and observation time. Require both the writer and the
   working operator to sign the same statement. Preserve the private
   evidence locally under the unique rehearsal ID. This protocol
   requires a separate member signature even if the working broker
   signed. It gives no signing authority to another person.
4. **Acceptance.** A home `sample` signs the written reference, number
   of positions, ordered position numbers and time. Check the original
   output before issuing it. The observation must be at or after the
   written statement and strictly before expiry. A retry returns the
   same sample. Duplicate positions and a different sample for stored
   bytes are invalid.

A successful replay never frees a dry slot. A rehearsal has no physical
start side effect. The original dry bid still requires the original
RFC-0024 no-start proof. A real start, if ever enabled, must be mutually
exclusive with that path before the first permit can leave the store.

## 4. Independent judging

Keep the first implementation to consenting home auditors. The caller
must provide current member records and exclusions from trusted local
state. A capability count does not authorize an individual score. Never
infer permission from a public listing or an earlier vote. For each
score, require the following in order.

- The home operator signs a `question`: sample reference, auditor
  Account in the RFC-0023 order, score task digest, issue and expiry.
  The auditor must also sign that same question before the trial can
  disclose any answer. Require a valid interval inside the rehearsal,
  following the sample.
  Exclude the writer, requester, suspended accounts, open cases and
  a repeated identity, handle, public key, operator or slot. Require a
  compatible pinned runtime. Use the original output and position order.
- The auditor signs a `vote`: question reference, checked scoring
  result digest, issue. Require it inside the question interval.
  Recompute the digest of each score and position from the raw values.
  Do not accept a different list at the same reference.
- Verify the full ordered prefix before accepting a new vote. Request
  two independent scores, and a third only on disagreement. Disallow
  a vote following a terminal decision. Do not send one judge the other
  votes. Keep the third question after both of the first two votes.

Apply the RFC-0006 comparison and fit rules to the independent home
votes. With two matching votes or a third vote matching at least one
prior vote, use the votes matching the last one. As in the ordinary
verifier, accept if at least one of the agreeing scores fits. Otherwise
refute. With three votes but no two deciding together, leave unresolved.
Fewer than two, or two disagreeing without a third, are pending. A
timeout can close an unresolved trial without certifying the writer.
Never apply the local trusted-member waiver. Preserve the exact
ordering and identities of deciding and contradicted contributions.

## 5. Boundaries

Check every receipt's complete ancestry before making a determination.
Keep acceptance, verification, posting, fetching, reporting and
publication verification distinct. The next accounting protocol must
cover the authenticated outcome, exact amounts, membership evidence,
sequence and digest on both sides and retain the original proof across
retries. No trial record can go on an RFC-0008 account. Do not offer
peer scoring until its own admission, verification and dispute paths
can enforce RFC-0011 and account for the writer's interests.
