# RFC-0021 — Signed membership and operator decisions

**Proposed first transport for [RFC-0009](0009-membership-and-invitations.md).**
A person can send a signed document to an operator they already know.
Two operators can exchange decisions the same way. This does not open a
listener, change `peers` or enable GPU use. Preserve existing member
commands, including manual registration, and existing manual peers.

## 1. Transport and authority

Use a separate, authenticated, encrypted channel chosen by the people
involved. Verify the expected broker keys by another trusted method.
These records contain public keys, handles and possibly private endpoints.
Do not publish them. Treat incoming data as untrusted. Never navigate
to a supplied endpoint, load a path from a message or run a supplied
command. A transport cannot approve, sign, access the operator CLI
or add a request to a broker's pending list.

Read at most 16 KiB per document, including whitespace. Parse strict
UTF-8 JSON objects with all fields required, no duplicate or extra fields.
Refuse unknown versions and invalid structure before storage or use.
Only an operator at the broker with the key for the intended database
may issue decisions. Owners hold their own member keys. Never pass a
member secret to an operator. A delegated setting, viewer or assistant
cannot authorize any action. An unrestricted shell under the owner or
operator's account has their authority. Keep the accounts separate.

A record carries `version` (integer 1), `body` and `signature`.
Use the same `SigningPayload`, Ed25519 signing and strict verification
as for other Hearth messages. Each row below uses its own domain
`hearth/introduction/TYPE/v1` followed by the listed fields in order,
each encoded as one field. Use UTF-8 text, signed big-endian 64-bit
Unix seconds and positive half-open intervals of at most 86400 seconds.
Use 32 lowercase hexadecimal digits for a fresh random ID. A reference
is the lowercase SHA-256 hex of the signing payload. Check the exact
signature of each linked record. Do not treat reserialized JSON as
the signing payload. Validate all names, keys and signatures using
Hearth's existing checks. Pin exact domain spelling and key.

| TYPE | Signer | Ordered fields |
| --- | --- | --- |
| `application` | Applicant | ID, Guild domain, broker key, handle, member key, audience, issued, expires |
| `decision` | Broker | Application reference, `approve` or `decline`, decided |
| `invitation` | Initiating broker | ID, initiator, recipient, protocol, issued, expires |
| `approval` | Each broker | Invitation reference, side, approved |
| `ack` | Each broker | Invitation reference, initiator approval reference, recipient approval reference, side, acknowledged |
| `end` | Either broker | Invitation reference, side, reason, ended |

A side is `initiator` or `recipient`. Each endpoint expands in place
to domain, broker key and canonical HTTPS origin including a trailing
slash. Reject user info, query, fragment, path, redirects or noncanonical
origin. Use distinct domains, keys and origins. The exact protocol is
`introduction/1`. It permits exchange of these proofs only. Additional
protocols require a fresh negotiation. A manually configured legacy
peer cannot consume these records.

## 2. Applying and deciding

Before signing, show the exact domain and pinned key, handle, public key,
what the Guild stores, the actual list of partners that can learn the
handle and key (or explicitly none) and the obligation to publish
results under an approved open license. The audience is the count
(unsigned big-endian 32 bits) followed by domain and broker key pairs
in strictly increasing domain order, at most 32, unique keys. Include
closing peers. Obtain the list from the operator and compare it with
the authoritative configuration again on approval. A change before
approval requires fresh consent. Explain that membership cannot make
public inputs or published work private.
Require explicit consent. Do not enroll a device, set an active profile,
fetch inputs, publish capacity or change worker state.

The operator independently verifies the account and member key with
the person. Confirm the application reference, not just the file name.
Check the applicant is distinct from the broker and protected key roles.
Under the database write lock, check the clock, pin the home domain
and broker key, recheck all signatures, look up the ID, then:

* An exact repeat of the same decision returns the stored signed reply
  even after expiry. A changed application or opposite decision for that
  ID conflicts. No repeat reactivates a suspended account.
* For a new decision require `issued <= now < expires`. Approval runs
  the ordinary member checks, including existing keys and handle aliases,
  and creates that exact member once. Save the signed decision and
  registration in the same transaction. Declining creates no member.
  Never create a second ledger or reset an account for a lost key.
* Verify the returned reply against the exact original signed application,
  pinned Guild, independently known broker and member keys, observed time
  and decision interval. A historical approval is evidence of the original
  decision, not an assertion of current access. Use the normal member
  authentication path to establish current access.

Persist the largest observed time for both applications and invitations,
including on expiry refusals. Reject new decisions on a clock rollback.
Do not roll the time fence back with an unsuccessful application.
There is no online application queue in this transport. A silent operator
can delay admission until expiry. A copied application grants no member
authority and cannot change the handle, key, audience or decision.

## 3. Two local operators

Retain a durable transcript keyed by invitation ID. Keep it separate
from manual peers, HTTP authentication and the lease, publication and
account registries. Pin the local database as above. Refuse a collision
with a manually configured domain or key, the local broker, a member,
a device or a viewer. Prevent simultaneous pending relationships for
either remote domain or key. Reject conflicts in the reverse direction
on startup and on later key registration. Reserve both domain and key
through active and closing states. Never reuse an ID. Preserve closed
records and old keys for history. Require exclusive, offline operator
access to the Guild during decisions unless all participants share
one configuration lock and authoritative peer set. In particular,
refuse a different peer list for the same running database even if
an alternate configuration omits all manual peers. Serialize startup,
configuration checks and operator writes on the same boundary.
Check standalone requests such as `hearthd peer jobs` before sending.
Keep invitation keys separate in both directions from foreign workers
with active leases or saved signed receipts.

### 3.1 Which configuration is authoritative

Before opening or migrating a database for an operator command, take
the controller lock on its resolved data directory. Reload the supplied
configuration under the lock. Reject a change of directory. Compare
the domain and sorted partner keys with the last configuration used
to serve that database, including when a managed controller is stopped.
Persist that list at controller startup under the same lock. Operators
must start the intended controller after a change of audience and once
after an upgrade from a schema without that record. A fresh database
can instead record its first audience with its first successful decision.
Keep a manual member's original Guild even before any private enrollment.
Refuse a different established home or a key already used for another role.

An offline operator can use a local Guild file matching the serving
configuration or work from the current controller profile. Never accept
an applicant's list as the authority. Check the current source, intended
keys, incoming signature and audience under the database write lock.
Serialize standalone manual visits against decisions for their entire
duration. Do not silently reinterpret a recorded invitation as a manual
relationship even after it expires or ends. Keep such keys and domains
out of manual configuration until an explicit migration is specified.
This restriction does not block a fresh mutually approved introduction.

Record a verified review's clock observation, including on expiry,
without assigning the database to a new Guild. A failed decision may
advance time but cannot change the home, audience or membership.
On a clock rollback only a previously saved member decision may be
recovered using the last durable time. Its recipient still rejects a
decision in the future. If an active controller holds the directory,
refuse these operator commands before migration.

### 3.2 Agreement

1. The creator pins both endpoints and signs the invitation. Issuance
   only proposes terms. Each operator explicitly confirms the full
   reference and peer pin before saving a local approval. A copied
   invitation alone is powerless. Allow at most 32 unexpired proposals
   awaiting completion per broker, checked in the same transaction.
2. Import only an expected peer's signature for the exact role, terms
   and version. Store both valid approvals before signing a local ack
   in a subsequent transaction. A crash in between leaves the agreement
   recoverable. An ack binds both exact approvals in initiator order.
3. The local state becomes active only with both acknowledgements
   for the saved approval pair. Before first activation require all
   timestamps within the invitation window, each acknowledgement no
   earlier than either approval, and none in the future. The active
   relationship survives the invitation expiry. Local activity cannot
   prove remote readiness. No scoped disclosure, work, voting or
   accounting is enabled by this protocol version. A future work
   exchange must check both parties again for every operation.
4. Before activation, decline or cancel permanently blocks an
   outstanding proposal. On expiry quarantine delayed approvals and
   acks. After activation use withdrawal. Record `end` locally before
   sending. Reasons are `decline`, `cancel` and `withdraw`. An authentic
   termination dominates earlier messages even if states differ.
   Move to closing immediately and retain receipts, disputes, ledger
   obligations and publication access until reconciled. This version
   creates no such obligations, so closing can complete immediately.
   Reconnection requires a fresh invitation and both approvals.
5. Serialize all transitions. Never replace a stored signature with a
   conflicting one. An exact repeat may recover a saved message but
   cannot advance a terminal state. Reject unauthenticated attempts
   without creating records. Clock rollback cannot revive expired
   proposals. Persist time observations and fail closed on uncertainty.

## 4. Acceptance

Pair two disposable Guilds without listing either as a manual peer.
Use an independently checked applicant, a stranger holding a copy,
a wrong broker, substituted keys, case aliases and duplicate IDs.
Interrupt a write and replay the exact approved and refused documents.
Confirm membership, balance and cases survive the retry. Repeat with
a dormant or suspended member. Invalid or missing evidence must never
register a new key.

Exercise both invitation directions. Drop either approval or ack.
Replay before and after a crash, before and after cancellation and
across expiry. Race withdrawal and activation. Check a legitimate
replacement and simultaneous proposals beside the refusals. Fill all
32 pending slots with distinct partners, refuse a second pending entry
for one partner, exercise the byte and time boundaries
and release capacity by expiry. Show that no invitation grants legacy
listing or lease access, no additional auditor is counted, no worker
starts and a pre-existing manual peer still works.
