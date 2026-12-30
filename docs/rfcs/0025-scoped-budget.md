# RFC-0025 — Eligibility and commitments for scoped shards

- **Status** Accounting rehearsal for the isolated RFC-0024 trial.
- **Requires** [RFC-0024](0024-scoped-selection.md), [RFC-0020](0020-managed-assignments.md) and [RFC-0008](0008-work-between-guilds.md).
- **Boundary** Do not issue a runnable permit, import a rehearsal record into a real account, publish an artifact or contact a remote service.

## 1. What counts

Joining a Guild, pairing a machine and disclosing a slot add no
auditors or credit. Two friends can connect and test a dry choice.
They cannot authorize bilateral generation by themselves. Keep the
following states separate.

1. An estimate describes the reviewed file.
2. A choice fixes a route and a physical hold.
3. An assessment rechecks the exact choice against current terms.
4. A reserved quote counts against subsequent assessments.
5. A delivery needs verified bytes and an authorized attempt.
6. Independent scores determine the verdict.
7. A member posting and an account acknowledgement each occur once.
8. A publication claim preserves the outstanding escrow. Only checked,
   accessible and matching data can settle it.

A valid earlier state alone never proves a later one. Keep the isolated
budget separate from real operations until the cross-Guild evidence
protocol has been reviewed. An ineligible choice carries no authority to
start. Silence keeps the reservation outstanding. Negative disposition
uses the exact same signed return as in RFC-0024.

## 2. Separate operator terms

Treat invitations and a price ceiling as insufficient for extending
credit. Use explicit signed terms for each operator, bound to one route.
Encode a version-1 record under `hearth/scoped/terms/v1` using the
field encoding of RFC-0024. Sign in this order.

1. Route reference, issuing Guild domain, issuing Guild public key.
2. Maximum concurrent commitments (positive u32).
3. Maximum exposure in NCU (nonnegative finite binary64 bits,
   canonical positive zero).
4. Issue and expiry (signed 64-bit UTC milliseconds).

Reject terms that precede either route decision or outlive it.
The home operator caps outstanding requests. The provider operator
caps outstanding offers to the requester Guild. Require both for a
foreign writer and one matching home record for a local writer.
Bound each assessment to the original decision, pins, membership,
approved runtime, next signed choice and the least applicable deadline.
Pin the exact terms on reservation. A higher limit supplied later must
not relax an outstanding smaller limit. A refusal or expired terms
stop new work and do not forgive existing obligations.

Keep all invited domains and keys out of manual peer configuration
as required by RFC-0021. An overlap blocks the entire decision.
Explicit trial terms never configure a peer. Respect any tighter
existing policy, case, closure or publication hold. Count liabilities
by domain across jobs, agreements and changes of device. A renewed
invitation cannot reset them. Do not copy balances from the remote
operator. Use the existing local RFC-0008 credit calculation, including
held and delivered work, the amount owed, write-offs and precision
checks. Zero provider credit allows repayment only. For the home
side compare prospective outstanding writer charges with its own
exposure limit. Never buy, trade or transfer NCU.

## 3. Eligibility at the moment of commitment

Evaluate at the home controller under its serialized view of the
current worker controller, as in the ordered two-store trial. Filter
to the current authenticated writer and the chosen job before
accessing or counting anything. Recheck the same conditions before a
hypothetical launch. Reject unknown versions without legacy fallback.

- Require an unreturned, active choice and a valid physical hold. Apply
  both operators' rules, member flags, the working member's individual
  case, and both Guilds' standing. Outstanding publication obligations
  and notices carry across links.
- Recompute the range of the chosen shard. Use its actual number of
  rollouts for the maximum sample and the ordinary full-shard
  denominator for the likelihood price. Use the existing scoring
  rule. Reserve generation plus two scores. Account separately for
  tie-break work and dispute obligations. Never describe this reserve
  as a hard maximum.
- Use eligible scoring offers from the home Guild in the preceding
  24 hours only. Require a compatible approved runtime, primitive
  and memory together on a single offer. Do not combine devices.
  Count each independent active member once. Exclude requester,
  writer, suspended members, open cases and anyone ineligible to
  judge that same shard. Never count a display advertisement.
  A foreign writer needs at least three independent home members.
  For local writing, preserve the independent vote and tie-break
  rules. An insufficient pool keeps the result pending. No grant to
  score follows from being counted in a capability estimate. Require
  separate, version-compatible consent for every actual scorer.
- Reuse the broker's decaying balance, existing reserved NCU and
  overdraft check. For a foreign writer the requester must cover
  writing and both scores now. For a local writer apply the ordinary
  initial writer test and reserve both scores as well. Count all
  open trial commitments before admitting another.
- Use a bounded reason such as `auditors_unavailable`. Do not reveal
  an auditor name, account, case, count or balance in a refusal.
  Distinguish an authorization failure from a financial reason only
  inside a verified, already authorized session.

## 4. Reservation and recovery

Keep a durable, signed commitment per choice at home with the quote,
both terms and the original audit reserve. Keep a separate record of
exposure on the provider side. A lost reply never authorizes a retry
with different terms. Use stable references and idempotent operations.
An unresolved preparation remains counted on the side where it
committed. No external call can be made in a database transaction.
In the dry trial, independently confirm a matched no-start return
before releasing each hold. Keep all evidence after release.

For measurements record the two local totals separately and check the
ordinary account tables before and after. A simulated reservation
changes no real NCU. Reject import of a rehearsal commitment as a
lease, receipt or account message. The trial never mints income.

## 5. Checks required for future settlement

Do not post an actual result until a separate reviewed protocol binds
the exact physical attempt and accepted digest to a compatible
account proof. A consumer must check the original grant, submission,
scoring sample, scores, verdict, exact amounts, bytes and chain of
account messages. Names and machine metadata do not substitute for
that proof. An incomplete audit cannot certify a result. A cancelled
job retains verified work and the claims of eligible scorers.

Test two eligible judges versus three, one person with multiple
machines, an expired offer, stale terms, cases, a late stop, a lost
acknowledgement, maintenance and restarts, a budget that fits the
writer but not the scores, and two simultaneous claims against a
single limit. Test delivery, audit disagreement, duplicate posts,
account re-import, missing output, mismatched bytes, a claim alone
and confirmed publication as distinct later events.

## 6. Signed reservation in the trial

After assessment, use two explicit transactions. The provider
prepares first. The home controller records the commitment only
after finding that exact provider record and rechecking the choice,
proofs, terms, budget and audit pool under the pair of locks. A
failure after preparation leaves only the provider exposed. A
retry reads the same durable evidence. Replaying either operation
requires the same live route and terms. No second claim against an
existing choice can replace the original cap, price or deadline.

Use these records with RFC-0024 §2 encoding. Each reference covers
the complete signed record body. Check signer keys independently.

- `hearth/scoped/pledge/v1` is signed by the provider. Encode in
  order the choice reference, bid reference, home terms reference,
  provider terms reference (empty for a local writer), writer and
  scoring reserves as binary64 bits, issue and expiry. The issue
  must follow or coincide with the choice and both terms. Set
  expiry to the earlier of the choice and all terms.
- `hearth/scoped/commitment/v1` is signed by the home operator.
  Encode the pledge reference and issue time. Require this time
  to be inside the pledge interval. Do not extend that interval.

Persist the signed terms with the preparation and copy both to the
home store with its commitment. Local work needs only the home terms
but uses both operations. Count open commitments to a domain against
the least applicable caps on each side, including expired and replaced
agreements with outstanding work. Count the home requester's reserve
across all destinations. Include ordinary open work to that peer.
When rechecking the same choice, verify the exact existing evidence
before counting that choice once. A later rejection blocks use and
does not cancel a prior reservation.

Each side ceases counting its own reservation only with a verified
return in that same ledger. A delayed home acknowledgement therefore
keeps the home reserve. Retain signed historical evidence. A trial
pledge, commitment or acknowledgement grants no right to launch,
submit, spend or publish.
