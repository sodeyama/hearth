# RFC-0031 — Apply to a known Guild from a Mac

**Source build proposal.** Use the existing application and decision
in [RFC-0021](0021-signed-introductions.md) through the bounded
[desktop helper](0028-desktop.md). No new wire format, key store,
operator privilege or network operation.

## 1. An individual can join without founding a Guild

Start with a known operator, a separately verified home domain and
broker public key, and an existing private member identity for that
domain. An owner who has lost an identity must contact the operator.
Never make a replacement automatically. Keep the private key in its
original location. Only the Rust command may load it.

Offer a member page under Network, separate from the two-operator
invitation and discovery. Do not require a live profile. Selecting
a file, changing a profile or finding a temporary code must never
interpret it as permission to sign. Do not derive a key or recipient
from a nearby device or incoming file.

## 2. Private local input for the existing commands

Keep the existing flags and output of `hearth join plan`, `sign`
and `verify`. As an alternative to the broker and partner flags use
`--pins-stdin`. Read one UTF-8 object, at most 8192 bytes, from a
pipe or redirected file. Refuse an interactive terminal. The operator
supplies a list of public partner domains and keys including closing
partners. The member checks the list independently.

* For this mode select a regular identity file up to 16 KiB. Keep the
  original file permissions check. Reject a final symlink at
  selection. Use a directory controlled by the member.
* Require `guild` and `broker_key` on every call. Match the former
  to the selected identity's Guild. The application and decision must
  still pass the original checks against the pinned broker key.
* For a plan require `partners`, an array of objects with exactly
  `domain` and `key`. An explicit empty array means the member has
  checked there are no partners. Never turn missing, null, incomplete
  or oversized input into an empty list. Reject this field for sign
  and verify. Never clip an audience. The original flags remain
  available for lists that cannot fit in the pipe.
* Reject positional arrays for objects, unknown or duplicate fields,
  trailing records and mixed input modes. Use the same canonical
  ordering and application validation as the original path. Do not
  echo invalid data, private material or file contents in errors.

## 3. Separate review, signing and decision

1. Select an existing private identity and enter checked public pins.
   Start with the audience unconfirmed. Require either an explicit
   confirmation of no partners or a complete nonempty list. Preview
   with the bundled command. Display the applicant, member public key,
   home and all partner domains and public keys, expiry, reference,
   retention on refusal and open publication obligation. Show no
   signing action for an invalid or stale response.
2. Sign only after the owner has reviewed this exact application,
   acknowledged the disclosures and explicitly chosen to sign and
   save. Require confirmation of the reference. Recreate the reviewed
   plan in a private directory. The helper must match the original
   reference, identity, home and time before signing. Use a fresh
   destination. Never overwrite a file, send the result, mutate a
   profile, register a device or enable sharing. On interruption,
   inspect the destination before trying again. Do not retry a write
   automatically.
3. Verify a saved signed application and a separate signed decision
   with the original identity and a fresh independent broker pin.
   Preserve the difference between a refusal, historical approval and
   an invalid response. A signed response proves neither present access
   nor sufficient independent auditors. Even two approved members in
   separate Guilds cannot commission foreign generation by themselves.

Discard a pending review, confirmation and any late response on a
change of input, profile or page. Check expiry and elapsed time again
at the write. Do not keep the choices across launches. Never expose
an identity's secret to Swift, logs or another person. An operator
checks ownership and decides separately under the existing procedure.

## 4. Acceptance

Use temporary identities and operators. Rehearse an application with
partners and one without. Test malformed pins, duplicate entries,
wrong Guild, stale review, change of key, reuse of a destination,
wrong decision, approval, refusal and a lost response. Confirm the
original flags still work and that no action enrolls a worker, opens
a connection or sends the document. Render the review with synthetic
data and show the separate operator step.
