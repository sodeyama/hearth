# RFC-0011: Selecting who may write an answer

- **Status:** Proposal. The CLI currently supports only the `peers` switch.
- **Requires:** [RFC-0009](0009-membership-and-invitations.md) and [RFC-0010](0010-machine-availability.md).
- **Amends for scoped jobs only:** [RFC-0002 §2](0002-single-guild-broker.md#2-manifest-changes) and [RFC-0008 §§3–5](0008-work-between-guilds.md#3-peering).

## 1. A choice the broker must enforce

Ren asks Jo to write answers. If Jo is away, Ren would rather wait than send
the questions to someone else. On another job Ren explicitly permits either
Jo or Lee. An ordinary local worker, a peer with a matching GPU or a third
member of Jo's Guild must not be able to take either job by polling first.

This choice covers **generation**. Ren must still show the manifest and work
to the operators who handle it and to eligible auditors. The final artifact
is open. Authorizing a writer gives no authority to approve the work, move
NCU, withdraw a publication or let another Guild subcontract the job.

## 2. An explicit audience

Preserve the exact behavior of manifests without the new feature. In
particular, omitted or false `scheduling.peers` keeps an old job local and
true allows the existing sharing rules. Never translate either case into
permission from a particular person to use their machine.

For a new job propose a distinct `hearth/v1alpha2` manifest and a mandatory
`scheduling.assignment` object. Reject `scheduling.peers` in that version,
unknown fields, missing or empty writer lists, duplicate identities and
conflicting modes. Keep the old parser strict. List a willing writer from
the home Guild explicitly if local writing is acceptable. A scoped manifest
requires likelihood auditing and retains the public inputs, runtime digests, numeric
verifier where applicable, license, target and deadline of the original job.

| Field | Rule |
| --- | --- |
| `mode` | `named` for exactly one writer or `automatic` for a finite list. No implicit local entry, wildcard or empty-list default. |
| `writers` | At most 32 distinct tuples of Guild domain and broker key, registered handle and member public key, resolved before signing. |
| `score_guilds` | At most eight approved peer Guild identities that may score a local text. Empty by default. This is a separate decision. |
| `device_scope` | Required private-set commitment for RFC-0020 own-machine jobs only. Never select a different member's machine. |

RFC-0020 starts with one explicit local writer, no external scoring Guild
and an audit on every shard. Write each writer as a table with `guild`
(the table `domain`, `key`), `member` (canonical handle and Guild joined
by `@`) and `key` (member key). Use the same Guild table for a scoring
Guild. The own-machine subset requires a positive `min_vram_gb`.
Keep `peers` entirely absent. Devices do not affect the count of members.

Use exact keys and ASCII case-insensitive handle matching. A name change,
key mismatch, new member with a reused alias or successor Guild requires
reconfirmation. A new installation of the same enrolled person does not
change the chosen person. The first version does not promise a particular
physical machine. Shorten the label in the UI only when it stays unambiguous.

The review screen lists the complete audience, the operators involved, the
audit exception, what will become public and the costs before requesting the
signature. The full manifest can reveal the roster to these recipients. Do
not offer this mode if disclosure is unacceptable. Sign the exact manifest
and derive the job ID as in RFC-0002. A changed scope is a different job.
Before submitting a replacement, show the
status and outstanding obligations of the previous job to prevent duplicates.
Never rewrite an existing signature to broaden access. An operator can
restrict or stop an assignment at any time.

## 3. Who may see and do what

Checks live at the brokers, including when a caller knows a job ID. Never
return a full list and rely on a desktop filter.

| Actor | Access before publication |
| --- | --- |
| Requester | Own job, attempts, permitted progress, results and expenditure. May cancel. |
| Required operators | Handle the signed job, validation, reservations, evidence, disputes and publication. |
| Authorized writer | View the offered job and only the shard and inputs of their own lease. Submit under their own identity. |
| Selected auditor | Receive just the material required for the assigned audit. No power to write the shard through this permission. |
| Anyone else, including home members | No restricted listing, status, manifest, output, progress, artifact or assignment. Answer lookups as for an unknown job. |

This is an access rule for honest brokers. It cannot keep public inputs
secret, prevent an operator from copying data, or retract material a member
already read. The original upload and publication checks remain mandatory.

The existing CLI's job list and detail paths must enforce these rules
too. In particular, protect `GET /v1/jobs`, a direct job lookup, its
`manifest` and `artifact`, lease output and new progress paths. Filter
**before** counting, pagination and serialization. Authenticate peer discovery
of eligible work for a specific verified member. For a scoring-only peer,
allow its operator to validate the offer and expose no ordinary writer view.
For an audit that requires the full signed manifest to check a scoped grant,
include this disclosure in the audience shown to Ren.

On a grant, give the working broker a durable entitlement to finish checking
that job, bounded to its own deliveries and the required public evidence.
This survives removal from live listings, cancellation and closing. Preserve
original signed accounts, receipts and publication tracking. Never expose a
whole peer account to ordinary members to show a single payment.

## 4. Choosing a shard

### 4.1 The provider's decision

Joining a Guild or publishing capacity grants no execution permission. The
owner explicitly chooses the allowed requesters and their Guilds, roles
(writing or scoring), primitives, model revisions and runtimes. Start with
none. The operator may further limit them. Apply a refusal before any allow,
with the most restrictive cap. Keep distinct controls for legacy jobs. An
empty desktop selection must never be passed through as an unrestricted
legacy offer.

Bind a worker's poll to the installed member, its current consent revision
and permitted scope. The broker receives only what it needs to select work.
Keep the reasons for schedule, power, idle, memory and thermal decisions on
the device. Propose a scoped grant that includes the verified requesting
identity and Guild, signed job, intended worker, task, terms and consent
revision. The worker rechecks them before fetching inputs and immediately
before starting the approved runtime. The old lease alone cannot do this.

### 4.2 Both brokers enforce the intersection

1. Authenticate the caller and require compatible versions for the member,
   both brokers and the worker. For discovery and grants bind the exact
   proposed worker to the requesting broker's view of the signed scope.
   Recheck consent and assignment at each broker. Negotiate scoped reads
   and grants on versioned endpoints. Keep scoped
   work off old endpoints, even if an old client could parse part of a new
   answer. Existing signed receipts and account synchronization still use
   the compatible evidence formats after a grant.
2. Compute eligible **writers** first. Apply existing job order, local priority
   and peer debt order only within the permitted set. A home worker outside
   that set can never win a race with a named peer. The working Guild remains
   free to run its own eligible work first.
3. Recheck the shard's phase, existing attempts, model, memory, runtime,
   primitive, worker capacity, audit eligibility, cases, publication holds,
   both parties' limits, requester funds and open leases in the grant
   transaction. Reserve the quote and audit under RFC-0008. Recheck these
   local decisions when a remote answer arrives. Never hold a database
   transaction open over a network call.
4. After an offer goes stale, check again. A named job waits for that same
   identity. An automatic one may use only another listed and still willing
   writer, after the first lease ends. Never relay a foreign lease onward.
   An obsolete grant racing a stop is returned without starting work.
5. Score a peer's text only at home. A peer may score a local text only
   through an explicit scoring grant. A scoring grant cannot authorize
   generation. Preserve all independent-vote, identity, sample, timeout
   and tie-break rules of RFC-0008 §5. A selected
   writer has no influence over who audits a foreign result.

If a named writer is excluded from another attempt by an existing rule,
show the reason. If the exclusion is permanent, offer cancellation and a
newly signed request. Never bypass a cooldown or a verdict by changing the
machine. An unsuccessful poll does not constitute a completed assignment.

### 4.3 Stopping and accounting

Record an owner stop locally before acknowledging it. Invalidate outstanding
polls, stop new polls and check that revision on late answers and after wake.
"Finish this shard" lets only work already executing continue. "Stop now"
interrupts its runtime and returns the unfinished lease. If offline, stop
locally and reconcile release or expiry later. Display that distinction.
Keep showing "stopping" until both the worker and its runtime have exited.
A worker process exiting alone is insufficient evidence. A new job needs a
new explicit start after a manual stop.
Neither action retracts a result already durably submitted. The existing
`worker --drain` flag still means to work until the broker offers nothing.

A requester's cancellation is different. Keep outstanding receipt, audit,
payment and publication duties. Do not substitute a new writer when the old
one has already delivered. Reconcile a lost acknowledgement with the original
lease and account before treating it as an unsubmitted result.

Keep an estimate, a reservation and a hard budget separate. A third score
or another audit can cost more than an ordinary estimate. Never advertise
a hard cap until its reservation rule also covers every remaining obligation.
A provider's exposure limit still counts held and delivered work, even if
payment is disputed. Credits stay with the earning member and cannot be
sold or transferred. Including a friend in a roster must not reset existing
per-Guild limits, audit history or cases. Track earnings by peer for review
of favoritism as described in RFC-0008 §9.

## 5. Evidence required before enabling scoped work

For every refusal include a control with only the relevant condition changed.

* Have another member request the list, status, manifest, progress, output
  and artifact directly, including after learning an ID. Exercise the legacy
  CLI as a home member as well as a peer. The authorized viewer still works.
* Let a fast home member and another member of the named Guild poll first.
  Neither gets the named generation. Stop Jo, expire a lease and restart
  both brokers. Only Jo can resume. Automatic mode can switch to Lee once,
  only if Lee is allowed. A duplicate or stale poll cannot duplicate a lease.
* Try an old peer, an old worker, an expired approval, a changed public key
  and an empty selection. No downgrade, listing or new lease. Ordinary
  unscoped CLI jobs still follow their existing rules.
* Change provider consent during lookup, immediately before launch and during
  execution. Simulate a restart and a lost delivery reply. No fresh work
  starts after stop. Credit only verified deliveries, once, even after an
  account page is repeated.
* Count one peer with many devices as one. Keep the jobs blocked when the
  requester or a previous writer is the missing auditor. Give a peer a local
  text to score only under the separate permission. A hostile score cannot
  decide a blame verdict alone.
* Let the chosen person stay silent, hold the lease or submit a bad result.
  Waiting, expiry and ordinary adjudication remain visible. An owner can
  cancel a stuck job. A named writer never gains an exemption from audit.
* A requester and a friendly operator may target credit at one collaborator.
  Test the exposure limit with outstanding deliveries, monitor concentration
  and check the result independently. Known operators remain a prerequisite.
