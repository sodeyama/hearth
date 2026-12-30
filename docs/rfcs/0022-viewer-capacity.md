# RFC-0022: One viewer's capacity directory

- **Status:** Isolated trial. Implements a subset of [RFC-0010](0010-machine-availability.md) §2.
- **Requires:** [RFC-0020](0020-managed-assignments.md) enrollment, and for a peer an active [RFC-0021](0021-signed-introductions.md) relationship.

## 1. Scope and agreement

Start empty. Separate the private enrollment inventory from a member's
voluntary advertisement. The audience is one member identified by their
full Account, including the two public keys. Tell the advertiser that
both operators can see any data sent across Guilds. Do not enable public
search or bulk audience selection. Do not accept advertisements from
a peer on behalf of a local machine.

An introduction still conveys no disclosure rights. For cross-Guild
reads both operators must separately sign a short-lived `capacity/1`
agreement for the exact active transcript. Bind each signature to
the invitation reference, initiator acknowledgement reference, recipient
acknowledgement reference, issuer Guild, protocol, issue and expiry
in UTC seconds. Require both valid signatures from opposite endpoints.
Both approvals must be issued at or after both acknowledgements
and last at most 15 minutes. The digest of their ordered references
identifies this agreement. Replacing either requires fresh consent.

For each operation both brokers check the saved transcript, local
authority, peer pin and current time again. No pending, closed, expired,
stale, legacy or unilateral agreement suffices. One broker vouches for
its own member only. Use a synchronous exchange between two disposable
controllers first. Do not connect to an origin in a proposal, expose
a new public route, or configure a legacy peer. Leave local views
independent of any peer agreement.

A silent broker can hide capacity and a dishonest one can retain a copy
or claim a member is still present. A member can lie about free slots.
Treat a missing answer as unavailable. Bound freshness, prevent a page
from being addressed to another member, and repeat all authorization
checks for work separately. Advertising does not poll, start a worker,
increase audit eligibility, free an assignment, reserve hardware,
delegate work, publish an artifact or change the ledger.

## 2. Member consent

Use strict version 1 signed documents under `hearth/capacity/*/v1`.
Use the field encoding of RFC-0020, with explicit option discriminants.
Use UTC milliseconds below. Require known keys and exact domains.
Limit signed records to 8192 bytes each. A local audience has no
agreement digest. A remote one must include the live agreement.

1. Request a fresh generation through authenticated owner control.
   Require the current local execution binding and a named audience.
   Issue an unpredictable challenge tied to this broker session. Show
   the owner the actual viewer, keys, operators, latest revision,
   agreement if any, and every proposed field before signing. Do not
   reveal whether an arbitrary viewer is registered to the advertiser.
2. Sign an update with the owner member key. Bind the complete private
   host, audience, challenge, positive sequence, revision, observation,
   expiry and all disclosed fields. A private host must never appear in
   a viewer reply. A fresh generation starts with a higher revision and sequence one.
   For a refresh at the same revision require unchanged disclosure
   permissions. Require the sequence to increase within a generation.
   Use positive 32-bit unsigned revision and sequence numbers. Reserve
   the last value of each for withdrawal. A new generation and a
   withdrawal each advance the revision by exactly one.
   A withdrawal for an outstanding first update consumes both revisions
   in one step. Preserve pending consent through ordinary refreshes.
   Withdrawing an audience retires the current and pending generations.
   The generation is the random 128-bit slot shown to this audience only.
   Check enrollment, current membership, device freshness, revocation
   and stop state before accepting and again on read.
3. An empty disclosure withdraws this audience only. Advance the
   revision and retire this generation, even when the worker is no
   longer offering. Permit the authenticated owner to withdraw without
   contacting a peer. A lost response cannot extend or resurrect any
   listing. Retain the highest revision and sequence across restart.
   Never reuse a broker session across restarts or time reversals.
4. Refresh every 15 seconds. Expire at the earliest of the original
   expiry, 45 seconds from observation, agreement expiry or loss of
   authority. Include the deadline of the device heartbeat available
   at acceptance. A later heartbeat alone cannot extend that deadline.
   Reject future records. Bound display by a monotonic
   deadline derived from the remaining lifetime. Invalidate cached
   state on a clock discontinuity or restart. Require a fresh signed
   observation to restore it. Fail closed on clock or storage errors.

## 3. Read contract

Show the advertiser's member account, an opaque random installation
reference unique to this audience and generation, observation, expiry,
revision, sequence, chosen short label, one offered slot for generation
and an exact pinned runtime. A busy slot has zero free. An accepting
slot has one. A hidden or expired device has no row. Offered GiB are
optional. Never include a raw target, pairing, execution key, stable
cross-audience host alias, schedules, network address, job or stop
reason. The label is chosen by the advertiser. Explain that reusing it
can identify the same machine. Do not derive fields from private
status, history, device names or other advertisements.

A viewer authorizes a request naming the issuing Guild, audience,
fresh random request ID, observation time and either an exclusive
cursor or an exact opaque reference. Its home broker authenticates the
viewer. For a remote request it signs the authenticated query for the issuer.
Sign each response with the issuing broker key and bind it to this
request, the exact ordered data, next cursor and observation time.
Verify current viewer authority, agreement and reply on return. Never
persist or serve a cached response after disconnect. Recheck freshness
after verification. Reject redirects and excess bytes before display.

Apply authorization before ordering and paging. Return up to 100
rows in ascending opaque reference order and an exclusive continuation
only when another visible row exists. A direct lookup is the same view
limited to one reference. A hidden, missing or expired reference gives
the same empty answer. Limit a viewer across all selections to 120
polls per minute, measured from the first poll of the window. Count
authenticated queries against that quota. Keep a single pending
challenge per execution and audience for at most 45 seconds.
Keep at most 32 pending challenges and 256
distinct advertised audiences per execution key over the trial.
A full directory must still accept refreshes and withdrawals.
Cap a page body at 240 KiB inside the 256 KiB control reply. Treat a
stale read as unknown and clear displayed availability by expiry.
No fallback to a
different audience, the owner inventory or sample data.

## 4. Acceptance

Run the two-Guild test in both directions, including one unsigned
side, a missing acknowledgement, restart, withdrawal, replacement and
delayed messages. Verify key, viewer, page and version substitutions
fail. Compare a permitted view with a stranger and a copied request.
Test both list and direct access. Check full pages and a viewer who
uses all their quota beside an unaffected viewer.

Exercise refresh, pause by withdrawal, stop, expiration, disconnection,
clock rollback and restoration, a stale sequence with a later expiry,
re-enrollment and a replay from before restart. Hide stale listings
without disturbing held work or its receipts. A delayed start of an
older attempt never updates capacity. Prove the legacy CLI and manual
peering still work independently.
