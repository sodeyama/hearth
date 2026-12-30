# RFC-0029 — Find a nearby invitation without connecting

**Proposal for the Apple silicon desktop client.** Extends
[RFC-0009 §3](0009-membership-and-invitations.md#3-inviting-another-guild),
[RFC-0021](0021-signed-introductions.md) and
[RFC-0028](0028-desktop.md). Keep the operator exchange unchanged.

## 1. One action per device

Provide independent actions for finding a nearby operator, announcing
a temporary code, and inspecting a signed invitation file. All three
start closed. A fresh profile, installation, relaunch, saved destination
or earlier permission never starts discovery. No display or agent
credential can start an announcement. Do not tie these actions to
offering the GPU. Leave local settings and emergency stop usable if
local network access is denied.

Before a LAN action explain what will be visible, which local interface
is selected and how to stop. Choose Wi-Fi or wired Ethernet. Allow one
action at a time for at most 90 seconds of elapsed time. Show a stop
control and remaining time. Stop on expiry, sleep, profile change,
leaving the view or closing the window. Invalidate the session before
cancelling. Ignore stale callbacks. Never retry on another interface
or silently restart on a wake or a permission change.

## 2. Local rendezvous

Browse or register only `_hearth-invite._tcp` in `local.`. Use the
selected interface type, with peer-to-peer links disabled. Generate
a new random instance name on every announcement. It consists of
`H1-` followed by 12 uppercase hexadecimal digits. Include no address,
key, profile, Guild, account, capability, invitation, approval or
identifier in application metadata. Add no TXT fields. Bonjour itself
can reveal network addresses, the machine's host name and the fact that
Hearth is in use. Declare the service and local network purpose as in
[Apple's local network privacy guide](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy).

The announcement uses an ephemeral port solely for the service lifetime.
Reject incoming connections without receiving or sending application
data. Fail closed on a name change. Never connect to a discovered
endpoint, resolve it into a broker, try a URL or send member credentials.
Keep at most 32 current, distinct, well-formed codes in memory. Discard
unknown formats, duplicates and retired results. A code is an untrusted
hint that two operators can compare in person. It can be copied and is
neither a secret nor evidence of identity. Do not persist or log it.

## 3. Review a file separately

Exchange an invitation through a channel the operators already trust.
Allow this path without local network access. Enter the local Guild
domain and both independently verified **public** broker keys. Select
one file locally. Never fill these fields from a network result or
extract trust pins from the invitation itself. Do not inspect the
clipboard or look for files automatically.

Extend `hearth tui --invitation FILE --once` with `--json` for this
offline review only. Use the existing transcript verification with
both pins, local side, reference and clock. A successful version 1
reply includes the reference, inspection and expiry times, phase, each
domain and HTTPS origin, key fingerprints, approvals, confirmations
and closure evidence. Return no key material, signatures, path, member
data or instructions to contact either side. A failed check has no
partial view. Preserve the existing text and interactive modes.

Display a snapshot with the inspection time and distinguish a pending
invitation, two recorded approvals, two confirmations, expiry and
closure. Do not show a file as a live relationship or proof of work
access. A local clock rollback invalidates the display. Do not infer
that an already active agreement ends on its activation deadline.
Discard the result if the operator changes any input or leaves the
review. Verification cannot write the broker database, enroll a member,
approve, exchange, activate a peer, set credit or submit work.

## 4. Acceptance

Test invalid names, service types and domains, replacement snapshots,
removal, a large result set, cancellation, permission failure, timeout,
sleep and late replies. Check a fresh installation without contacting
the LAN. Exercise the same document from each operator's point of view.
Reject substituted keys and changed evidence. Check a manual review
after discovery fails. Keep actual discovery between consenting machines
and approval by both operators as separate acceptance steps.
