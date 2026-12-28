# RFC-0016 — One experiment on a separate display

**Private trial · extends [RFC-0013](0013-multi-machine-control.md) and
uses the pinned transport from [RFC-0015](0015-private-devices.md)**

A researcher wants to leave a terminal displaying an experiment without
leaving a signed-in member session on it. A viewer can read only an alias
and the fields the submitting member has approved for a single job.
Authorization ends when the owner revokes the grant or its time runs out.

## 1. Boundaries

Enable only on controllers that opted into private device control. A
console profile on the display specifies the broker URL and public key.
Use a dedicated installation under a separate OS account. The display
has a fresh signing key for each grant. The broker never treats that key
as a member, peer or worker. The viewer cannot inspect inventory or
ledger data, fetch outputs, change settings, submit, cancel, stop or
approve work. A local tool with a configuration grant receives none of
these rights. Existing static snapshots remain independent of live access.

An offline display has no effect on the job or its requester. A stalled
request can consume a connection until the transport timeout. Refuse
oversized messages. Never use viewer reports for credit, auditing,
scheduling or policy. A dishonest viewer could save or copy what it saw.
Revocation blocks future reads. It cannot erase an earlier observation.
An alias is visible to that viewer, so use a neutral name without personal
information. Verify the intended display with its operator out of band.

## 2. Request and approval

1. The viewer creates a local key and a 128-bit random lowercase hex ID.
   Sign a version 1 public request using a length-prefixed `SigningPayload`
   with domain `hearth/display-request/v1`. Bind in order the home Guild,
   intended member ID, verified broker key, ID, viewer public key, issued
   and exclusive expiry seconds (signed 64-bit big endian), and the scope
   `one-job`. The fingerprint is the complete SHA-256 of that payload.
   The request may live for up to 900 seconds.
2. The owner compares the full fingerprint separately. Sign an approval
   over the exact request, job ID, alias, fields and lifetime with the
   member key. The broker verifies both signatures and checks ownership
   of the job before revealing any job-specific information. The alias
   has 1 to 24 ASCII letters, digits, dashes or underscores. Choose
   `phase`, `counts` or `both` and 1 to 3600 seconds of access. A suspended
   member cannot grant access. Limit simultaneous active grants to 32 per
   owner. Refuse reused identities, viewer keys or device keys.
3. Record the original grant using controller time. An exact retry returns
   the same expiry and current revocation. Reusing the ID with a different
   approval fails. Each viewer key is for one grant for its lifetime.
   The owner may list active grants and revoke any of their grants,
   including an expired one. Revocation is final.

The same approved request cannot be redirected to another controller,
job, viewer or owner. A second job requires a new key and approval.
A member cannot delegate somebody else's experiment.

## 3. Reading and revocation

Use signed POST requests with a fresh nonce on every attempt. Apply the
same HTTPS, literal loopback exception, strict body limits, signed answers
and timeouts as private enrollment. Both messages pin the controller key
and carry version 1. Both endpoints reject caller substitution.

| Endpoint | Caller | Rights |
| --- | --- | --- |
| `/v1/devices/display-owner` | Member | Grant, list active, revoke for this owner |
| `/v1/devices/display` | `display:ID` | Read the authorized projection for ID only |

Recheck signature, expiration, revocation, the requesting member's
standing and job ownership at each read, including a byte-for-byte copy.
Check the grant and read the projection under one database transaction.
Never cache a successful reply for future reads.

Each answer binds the public request ID and fingerprint, alias, field set,
observation time and expiration. Phase is open, cancelled or closed.
Counts include total, open, verified, audited and failed shards. Omit
unapproved fields. Never send the Guild job ID, member name, device IDs,
attempt history, brokers, hashes of results, outputs, manifests, NCU or
other jobs. Do not accept a query parameter that widens the projection.

The interactive view uses only this channel. Discard previous data on
denial or loss of connectivity. Locally expire a displayed observation
even if a request is still pending. Always distinguish unavailable from
completed. Never fall back to a member identity.

## 4. Migration and acceptance

Schema 26 retains viewer grants and revocations separately from the
ledger. Back up the complete stopped data directory before opening a
Guild on the newer build. Earlier binaries cannot reopen this version.

Test separate accounts, a wrong private key, a wrong owner, a second job,
a changed grant, stale proofs, denied fields, limits, a suspended member,
copies sent after revocation or expiry, and a controller restart. Inspect
an actual terminal and the wire reply for unapproved data. Test that a
viewer cannot stop a service or send an owner command, and that revoking
one display does not change the experiment or any other grant.
