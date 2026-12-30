# RFC-0030 — Review a provider's limits before offering work

**Proposal for the source build.** Applies [RFC-0008 §6.2](0008-work-between-guilds.md)
and [RFC-0025 §2](0025-scoped-budget.md) to a local planning tool. No
change to the records on the wire, signature rules or live admission.

## 1. Which direction?

A member wants to offer generation to a particular requester in a
different Guild. Their operator needs to know how many outstanding
quotes the provider could carry for that Guild. The owner's permission
is personal. The financial limit covers **all** work for that peer.
It is independent of the member balance and cannot be transferred.
A shortfall in one check cannot be offset by passing another.

Keep the two controls distinct in help and in the app. A manual
peer's `max_open_shards` limits how many of **our** shards the peer
may hold. It cannot stand in for the provider's `max_open` on an
invited route. Do not add an invited domain or key as a manual peer.

## 2. A local scenario

Support `hearth scope limits --input FILE --json` and a matching view
in **Trust and ledger**. Accept one version 1 JSON object, up to
8 KiB, from a regular file or standard input (`-`). No configuration
overrides, credential, saved default, network lookup or live balance.
Reject unknown and duplicate fields. Treat the entire input as private.

* Identify one provider Guild and a fully qualified requesting member.
  A proposed owner rule names exactly one recipient and one primitive.
  A proposed operator rule names one requesting Guild, one primitive,
  a positive count of open commitments and an optional nonnegative
  exposure limit in NCU. Omitting either rule blocks every attempt.
  Omitted credit also blocks repayment. A zero limit allows repayment
  only. The scoped generation trial supports `rl.rollout` only.
* State the provider's prior deliveries, own obligations and write-offs
  explicitly. For this scenario, prior deliveries are closed. Include
  every outstanding held quote in order with its original count and
  exposure limits. Reject a contradictory history or an invalid amount.
  This tool cannot represent a live account with an undecided delivery.
* Try a sequence of 1 to 32 new commitments at the same positive writer
  price, with no payment, return or release between them. Start with
  the tightest outstanding and proposed limits. Count every hold across
  jobs for that Guild and keep existing obligations, even when the new
  limit would already be exceeded. Use the ledger's exact quote checks
  before each addition. Never round the cost down to fit.
* Report the number that fit and the first stopping reason. Do not
  infer capacity beyond the requested sequence. This count measures
  credit and concurrency across a Guild. It does not measure free
  devices or change a worker's one-slot limit.

Both the trial broker and local review use a single pure quote window
in `hearth-core`. A broker supplies its own local account, open count
and smallest held quote. Reject inconsistent held amounts, missing
bounds and arithmetic errors. Recover existing commitments before
testing another one. A failed update cannot change the window. The
review path cannot replace the broker's account or signed terms.

## 3. What a result means

The CLI and Mac app show the same result for the same input. Do not
echo member IDs, names, account inputs or paths to standard output.
The app clears the result after an edit or profile change. Display
limits as a proposal only. This is not a way to give consent on
another person's behalf. No output is accepted as signed provider
terms, a profile update, a grant or permission to work. Never expose
private account data to an agent by default.

Actual work still requires the independent checks in RFC-0024 and
RFC-0025, including pins, live membership, audit eligibility, available
funds, runtime, current reservation, signed terms and both approvals.
A missing or stale live account prevents admission. Never populate
missing live values with numbers from this scenario.

## 4. Checks

On an empty ledger a limit of 0.40 NCU and three requests at 0.20
must fit two and stop the third. Test a price just over the limit,
omitted versus zero credit with and without debt, partial repayment,
prior holds with tighter limits, an exhausted count, wrong recipients
and work types, malformed records and loss of numeric precision.
Check both interfaces without a broker, network access or an identity.
