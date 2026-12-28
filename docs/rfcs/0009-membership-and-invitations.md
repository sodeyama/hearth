# RFC-0009: Joining a Guild and accepting an invitation

- **Status:** Proposal. No desktop client or invitation protocol ships yet.
- **Scope:** Known operators on a private network. Extends [RFC-0002 §7](0002-single-guild-broker.md#7-authentication) and [RFC-0008 §3](0008-work-between-guilds.md#3-peering) for new invitations only.
- **Motivation:** [The first Mac invitation trial](../mac-invitation.md)

## 1. What an invitation does

Joining a Guild, connecting two Guilds, advertising a device and starting a
worker require separate decisions. None authorizes the next. Membership is
enough to submit a local job subject to Guild policy. A person with no spare
compute can join and request work.

A person normally joins a group that has members who can audit. They may
instead found a Guild, take responsibility for its broker, and invite others.
An operator approves members and peer relationships. A member cannot do
either by accepting a link. The owner controls each machine. Operators cannot
turn on workers. The operator interface is local to the broker host.

## 2. Member admission

1. The owner chooses a handle and creates a member key on their Mac. An
   application contains the Guild domain and broker key they intend to join,
   the handle and public key, an application ID and an expiry. The applicant
   signs these fields. No private key leaves the Mac.
2. The operator checks control of the external handle independently, checks
   the application's signature and verifies the intended key with the person.
   Possession of a link alone establishes none of these facts. Use the name
   rules in [RFC-0001 §3.1](0001-protocol.md#31-identity).
3. Pending and refused applications have no member access, including through
   existing CLI routes. Approval activates the exact application once, in the
   same transaction as registering the identity. A matching repeat returns the
   original outcome. A changed key or handle needs a fresh application.
4. Before joining, the person sees what their broker stores, which peers will
   learn their handle and key, and the open publication requirement. The app
   verifies the approval from the pinned broker and shows the resulting
   membership. No model download, LAN announcement or poll for work starts.

Member identity remains the unit of accounting, concurrency and audit
independence. Compare handles ignoring ASCII case, or match public keys, across
Guilds. A second device never creates another vote or another balance. For the
first desktop trial, bind one active desktop installation to a member at a
time. An installation label is neither proof of a person nor a signing key
for receipts. Existing CLI credentials keep their existing scope. Replacing
a label cannot revoke a copy of a member key.

On loss of a key, suspend its access, stop granting new work, preserve the
identity, historical keys, obligations and evidence, and require the operator
to verify the person again. Do not issue a new identity to clear debts, cases
or previous attempts. Until a key transition with continuity of history is
specified and supported, leave recovery to the operator and refuse automatic
re-enrolment. An old signature remains checkable against the key at the time.

## 3. Inviting another Guild

A LAN announcement, if enabled by the owner, indicates only that an invitation
endpoint is available. A person may exchange the invitation another way. In
either case, verify the broker keys with the operators through a channel they
already trust. Use authenticated encrypted transport. Do not follow redirects
or use a discovered address to send member credentials.

### 3.1 Agreement

An invitation names both Guild domains, both broker keys, approved endpoints,
a fresh single-use identifier, issue and expiry times, and exact protocol
versions. Both operators approve the same record. Each side signs its own
decision. Any change requires a new invitation. Each sets its own credit and
work limits locally. The stricter applicable rule always wins.

| Local state | What the broker can do |
| --- | --- |
| Discovered | Show the candidate locally. No work or membership access. |
| Pending | Exchange the invitation and decisions only. Never add a pending key to the active peer list. |
| Agreed | Both signed approvals are durable. Exchange activation acknowledgements for this invitation only. |
| Active | After receiving the peer's signed acknowledgement, allow authenticated peer traffic under the agreed versions and local policies. |
| Closing | Stop new leases immediately. Retain access only as needed to settle existing work. |
| Closed, expired or declined | Reject new work and reactivation by a delayed message. Retain history. |

A broker acknowledges only after saving both valid approvals. An acknowledgement
is evidence of agreement, never permission to override a later local stop.
While peers disagree about activation either may refuse work. A lost reply can
be requested again. Before activation, cancellation or expiry takes precedence
over late acceptance. After activation, withdrawal starts closing. A remote
decision can take time to arrive. A local stop takes effect without a receipt
from the other side.

Use the signed, versioned payload and replay rules of RFC-0002 and RFC-0008 for
authenticated traffic. Keep the invitation identifier, exact terms, decisions,
state and terminal outcome across restarts. A decision from another protocol,
invitation, key or audience has no authority here. Serialise transitions and
make duplicate deliveries idempotent. For this trial, cap messages at 16 KiB,
queue at most 32 pending invitations per broker, and expire an unaccepted
invitation after at most 24 hours. Rate-limit unauthenticated attempts and
keep them out of the approval queue until an operator starts a pairing.
An active agreement survives the expiry of the invitation that created it.

Before full approval, authenticate only the pairing messages against the
out-of-band key, over a dedicated channel. Bind each decision to the complete
invitation, its role and its action. A broker saves one acknowledgement for
each exact set of approvals. A duplicate request can recover that same
acknowledgement after restart, including when the other broker is still in
the agreed state. A revoked agreement cannot be reopened with it.

### 3.2 Compatibility

Existing manually configured peers can read shared jobs as soon as one side
adds them. Keep that CLI behavior for those agreements. Do not silently turn a
manual entry into a mutually accepted invitation. Refuse a new invitation
that collides with an existing domain or key until the operator reconciles it.
Keep pending records outside the registry used to authenticate job, lease and
account requests. No fallback to manual peering on negotiation failure.

## 4. Lending a shard

The requesting broker remains the authority. A green connection does not
promise an assignment. Apply **all** of [RFC-0008 §4.1](0008-work-between-guilds.md#41-which-shards)
at each grant, including these distinctions:

| Operation across Guilds | Who must be available in the requesting Guild |
| --- | --- |
| Generate | At least three eligible members besides the requester. |
| Score a locally generated text | At least three eligible members besides the requester and the writer. |
| Score a peer's text | Only members of the requesting Guild may score it. No outsourcing. |

Eligibility uses offers in the preceding 24 hours, a compatible approved
runtime, primitive and sufficient memory together on one machine, no open
case, and the exclusions for this shard. Two offers from one person count
once. Keep this count separate from current presence and the actual scores
received. Normally two members score a peer's text and a third resolves a
disagreement. Apply the original timeout, restart and payment rules even if
somebody leaves. Do not appoint a replacement identity to reach quorum.

A shared job requires likelihood auditing. Check credit for generation and
two scores, cases, limits and the writer's identity even when three members
qualify. Show the requester a reason and a next step, such as "2 of 3 eligible
members. Ask another member to offer this runtime." Do not disclose private
member cases to explain an aggregate count.

## 5. Checks before enabling invitations

* Drop one side's approval, duplicate a decision before and after a restart,
  and deliver it after cancellation. Only the matching live agreement on both
  sides may activate. A pending key cannot list even one shared job.
* A member, an operator of a different Guild and a person with only a copied
  link cannot approve on behalf of the owner. A real operator can. A second
  application under a case variant of the same handle creates no new vote.
* Offer two compatible members and a third with too little memory, an expired
  offer, a previous failed attempt or an open case. Block each case and show
  that a fresh eligible third member permits generation. Repeat for scoring
  with the writer excluded. Never accept a worker matching a local member.
* Stop a peer holding a lease, finish an existing receipt and synchronize the
  account twice. A held result must neither be lost nor count twice. Decline
  further leases. Preserve access to check the promised publication.
* A silent operator can delay admission. Expiry frees the pending slot. An
  operator who approves aliases can still misrepresent people. The trial
  relies on known operators and the existing rule counting a peer as one.
