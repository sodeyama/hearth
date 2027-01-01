# RFC-0012: A terminal for members and a limited view for their tools

- **Status:** Proposal. See the [status table](../../README.md#status) for implemented parts.
- **Builds on:** [RFC-0002](0002-single-guild-broker.md) and [RFC-0008](0008-work-between-guilds.md).

A member can check the same job in a terminal and in a conversation.
A tool may suggest work. Only the requester can decide to spend NCU and
accept the publication obligation. No new principal can sign, run or audit
work under this proposal. The broker remains the authority on jobs.

## 1. Choosing a view

Running `hearth` with no arguments opens `hearth tui` when both input
and output are terminals. Preserve the existing help and exit status
when either stream is redirected. An absent identity leads to setup.
Only an explicit `--demo` selects sample data. Label those examples
from the first frame and never check membership in a demo. Installation
and opening a dashboard never start a broker or worker.

`hearth tui` selects a view once, from a snapshot scoped to the current
member and broker. An explicit `--job ID` or `--review ID` opens just that
target after checking access. Reject conflicting selectors. A missing or
inaccessible target gets the same explanation, never a different job.
Opening a proposal does not authorize it.

With neither selector, take the first applicable row. Keep the reason
visible. Support each row only when the client has the required evidence.

| Evidence | First view |
| --- | --- |
| A managed worker is stopping and its exit is unconfirmed | This Mac, intake closed |
| No configured membership | Setup, offering off |
| Connection lost | Last permitted observation with its age, or connection help |
| A verified artifact needs a publication report | Results and deadline |
| An eligible proposal requested by the owner awaits review | Review |
| Work is open, cancelling, or awaiting assembly of verified outputs | Experiments |
| A managed worker is offering compute | This Mac |
| Otherwise | Network |

Show a single matching item in detail. For several, let the owner choose
from a list. Order publication obligations by deadline, ties by ID. Never
interpret a remote label or a priority in a prompt as urgency. A closed job
with nothing verified needs no publication. A report awaiting a verdict
is not a request to upload again.

`H` re-evaluates this order without a selector. Updates can change values
and badges, never focus, the selected identity or edits. If a row disappears
do not silently substitute another target. Withhold data as soon as authority
is lost. A manual stop is always accessible for a managed worker, even
during a failed network call. Never control unrelated processes. Closing
the view does not cancel a job or forgive an outstanding obligation.

## 2. Owner reads

The offline [rollout editor](0028-desktop.md#unsigned-experiments) uses
`hearth rollout --catalog` and `hearth rollout --input FILE`. A single
dash reads at most 8 KiB of UTF-8 JSON from standard input. Require one
complete specification. Only an explicit `--out NEW_FILE` writes an
unsigned local draft or a writer-free selection template. Keep paths,
raw input and member names out of replies. The version 1 JSON response
describes the cost, mode and digest of the candidate. This owner command
requires no profile, network or secret. It adds no agent or MCP authority.

`status [ID] --json`, `balance --json` and `validate FILE --json` opt into
a versioned object. Preserve existing human output without the flag.
`watch ID --jsonl` emits one event per line. Diagnostics, terminal controls,
local paths, response bodies and secrets do not belong on these streams.
Use `version: 1`, `ok` and a stable error code on failure. Use a nonzero exit
for bad input, unavailable targets or permanent failures. The ordinary
owner CLI has access to credentials and must not be given to a tool.

Use signed member calls, bounded time and response size. Validate the
requested ID before constructing a path. The legacy list can include other
requesters. Filter it against the credential's canonical ID **before**
display or export. Check the ID and requester on detail responses too.
No scoped-job authorization is inferred from this client-side projection.
[RFC-0011](0011-scoped-assignments.md) requires enforcement at both brokers.

Show total, open, verified and failed shards. Audited and doubtful are
subsets of verified. Abandoned attempts are a separate count. An unknown
assignment or member credit stays unknown. Only a digest makes an artifact
available, and only the account proves payment. Sanitize untrusted strings
before rendering and preserve the full ID wherever ambiguity would matter.

On subscription send a full snapshot. Send changed snapshots, a periodic
liveness marker and a stale marker on lost contact. Use a sequence number
within one stream. After loss or a new subscription, begin with a fresh
snapshot. Poll one request at a time with bounded backoff. Do not turn
missing observations into zero counts, infer a new lease, or retry a
write. Revocation ends access to the old projection.

## 3. Agent boundary

The default is no sharing. A tool sees neither the owner's connection
nor the broker's member feed. Use a finite, explicitly selected projection
of a job: an opaque reference, counts, state, freshness and a next action.
Exclude credentials, identities, job text, prompts, artifacts, destinations,
balances and broker addresses. Bound request size, output, lifetime and
work per call. Reject unknown operations and fields. Neither JSON on
standard input nor a local MCP server may interpret a string as a command,
a network address, a path to open or a runtime to install.

For isolated tools, an owner may make a short-lived projection available
and revoke future reads. The only proposal is for an owner-approved fixed
template. A tool may decline to respond, repeat a request or return invalid
data. Silence leaves everything unchanged, duplicates refer to the same
draft, and invalid or expired input cannot advance it. Use a separate
exchange for each intended reader. Never let a tool choose the scope of
its own grant. A copied report cannot be recalled.

Standard I/O is a transport, not process isolation. An unrestricted shell
with access to the owner's key or terminal can bypass a tool policy.
In that environment use only a deliberately exported summary and a
manually imported proposal. Do not expose a member socket, inherit secrets
into an agent, or configure a remote service automatically.

### 3.1 One historical observation of a stop

A member may also export one short-lived aggregate from the private
[stop read](0020-managed-assignments.md#34-private-preview-and-observation).
Only the owner chooses the request. Use a new file, a fresh random
reference and a separate export for each intended reader. Obtain a
fresh response from the pinned home. Require its time to be within ten
seconds of local time. Start at the earlier whole second, keep the
observation for at most 60 seconds and refuse it at expiry. No polling
or refresh from this file. This mode conveys no approval or control.

Use a local version-two summary containing version, observation and
expiry seconds, and one stop object. Include only the random 32-digit
lowercase hexadecimal export reference and the consistent counts of
RFC-0020 §3.4 inside that object. Never include a request, job, device,
member, origin, key, pairing, attempt, revision, or individual status.
This is an unsigned snapshot for display. A reader can keep a copy or
misstate it. Never use an export as authoritative evidence of any
state, permission to run, or proof that someone returned a machine.

The regular reader accepts only `hearth_capabilities` and `hearth_get_stop`.
Neither takes arguments. Return counts only to the latter. Include
the observation and expiry seconds in both replies. Never interpret
this as a proposal, decision, job grant or live socket. No agent
operation may select a request ID or retry a stop. Bind an MCP
session to the entire original projection, including its reference
and counts. If a grant changes or lapses, the reader loses access.
The existing version-one projections keep their formats and operations.

### 3.2 One read for a constrained host

An operator can choose a brief reader before starting an isolated
session. Use the same source and validation as the regular reader.
This is a convenience for a host that cannot reliably select tools or
copy references. It grants no new operation on the broker or inbox.

* With `hearth agent --brief --json`, read the selected source once.
  There is no request on standard input. Without a source, return
  only the existing off response. Refuse an invalid or expired source.
* With `hearth mcp --brief`, expose only `hearth_brief` with no
  arguments while the original grant is valid. Accept neither the
  normal tools nor parameters selecting an object, action or source.
  Without a valid grant keep only the default off capability. Once a
  session loses its grant, a new export requires a new session.
* Choose exactly one existing read from the validated projection.
  For a job use the shared list including its cursor. For an offer
  return the pending proposal for its only template. For a decision
  return the owner's decision for that draft, even if the same export
  also contains a job. For a stop return only the historical counts.
  Mark whether progress is live or a snapshot. Include observation
  and expiry times. Leave an uncertain submission uncertain.
* Render those facts directly in the text of the brief MCP response
  and in `hearth agent --brief` without `--json`. Keep the same typed
  data in structured content and the JSON command. Use fixed labels,
  numbers and explicit decision states. Never copy free text, private
  references or a command from a grant into the rendered text. An
  unavailable observation cannot become a success or a zero count.
* Hosts keeping a job reference and a cursor can continue to use the
  regular reader to check changes. Never carry those values between
  grants. A brief reader keeps no model state, has no signing or
  submission authority and cannot grant itself another view.

Test equality with the corresponding regular reads, repeated calls,
both MCP handshakes, expiry, invalid arguments, replacement and loss
of scope. Keep the regular reader and its tool list unchanged.

## 4. Decisions and recovery

Read a draft as untrusted data. Resolve it against the exact locally
approved manifest and owner. The first live mode is home-only. Refuse
peer sharing, arbitrary code and unsupported assignment modes. Never
translate a named writer to `peers = true` or to unrestricted local work.
Joining, listing capacity, accepting work and submitting a job are
independent decisions.

Show the actual audience, workload and pinned inputs, audit, estimate,
collateral when known, license, destination and deadline before the
owner can sign. An estimate is not a cap. Changed bytes, identity, scope
or expiry require another decision. Neither opening a screen nor repeating
Enter confirms. Refusal creates no job.

Use the job ID derived from the exact bytes, requester and Guild for
recovery. Before sending, record the intended ID. On an uncertain response
look it up, never produce a different ID or automatically resubmit.
Repeated submissions of identical signed content retain RFC-0002's
idempotence. Submission, delivery, verification, member credit, publication
report and confirmed publication are separate events.

### 4.1 Detached proposals

Use this mode when the tool cannot be trusted with a live connection.
The owner explicitly selects one validated home-only template. Keep a
private copy of those exact bytes and give the tool only a short-lived
reference, counts, estimate and a reference to return for review. Each
export uses fresh references. Preparing it twice gives the same proposal.
The tool cannot change parameters, select a different audience or issue
a command. A copy has no way to learn a later decision on its own.

Bind the private record to the broker, canonical member ID, public key,
random references, expiry and exact manifest with the member's existing
signature mechanism. Use the separate domain `hearth/local-proposal/v1`.
This seal never leaves the owner or authorizes a broker request. Recheck
it on opening and at decision time. The proposal expires in 15 minutes.
Never follow paths from a record or a tool message.

The owner explicitly selects a private inbox. Only an owner-requested
proposal in that inbox can be suggested at startup. Show the stored
copy, including its digest. Editing the original file cannot edit a draft.
Changing the copy invalidates the seal. In this mode the original file
must be exported again to propose changes.

Review and approval are separate. Show all terms before enabling a
second, deliberate confirmation bound to the job ID. Require an
interactive owner terminal. Ignore pasted confirmation keys. The
terminal cannot authenticate a human against a process controlling
that same terminal. Keep it and the key outside any agent sandbox.

Record refusal or intent by exclusive creation. Persist the record
before the first submission attempt. A duplicate decision or crash
after recording intent can only look up that ID. Preserve uncertain
decisions across restarts even after the original proposal expires.
Never present a confirmed job as pending for a second submission.

### 4.2 A local reader with a separate OS account

For a live read on macOS or Linux, allow an owner to name one distinct,
non-root local user and one of the owner's jobs. This grant covers the
entire reader account, including processes other than the intended tool.
Isolate that account from the member key, terminal, private inbox and
unrestricted shells on the owner's account before granting access.

Require explicit confirmation in the member terminal before binding an
AF_UNIX stream socket in a directory controlled by the member. Reject
an existing entry. Verify the connecting user's effective ID from the
kernel. Have the reader verify the owner the same way. Neither side
accepts a claimed ID in a message. See the platform interfaces on
[macOS](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man3/getpeereid.3.html)
and [Linux](https://man7.org/linux/man-pages/man7/unix.7.html).

Each connection delivers at most one fresh, bounded snapshot of the
chosen job, with a random reference stable only during this grant.
Read a job at most ten seconds old. A grant lasts at most 15 minutes.
Its expiry and reference are fixed. A stale snapshot ends the grant.
Keep the last observed time visible to both the tool and the member.
The reader sends no application data to the member. The member never
opens a tool-supplied path or acts on a message from a reader. Only
detached exchanges can carry a proposed template.

End the grant on revocation, expiry, lost authority, missing observations
or terminal exit. Withhold data if freshness is uncertain. A new grant
requires a fresh reference and a new session. A path left behind by a
crash grants no access. Never take over another process's socket.

### 4.3 Returning a decision to the same conversation

After reviewing a detached proposal the owner may explicitly export a
new observation for that draft. The owner selects its ID in the private
inbox, checks the seal again and makes a new file. The first copy never
updates by itself. Use the original random draft reference to link the
two messages. This reveals their relationship to the intended recipient.

Report a local rejection, an expired proposal or an uncertain submission
as such. An intent alone is never proof of submission. After an intent,
require a current owner read of the exact job to report it as submitted.
In that case include a new, unrelated job reference and the same limited
counts as an ordinary export. Keep the real job ID on the member side.
Do not treat a separate job with the same content as an approval of a
rejected proposal. A reply neither changes the decision nor extends the
validity of the original offer. The owner can send another observation
if a lost response is resolved later.

## 5. Acceptance

* Exercise every starting row and conflicting states. Try an unknown
  selector, an unauthorized job, stale data, a replaced row, and a
  notification while editing. Restore the terminal on exit and error.
* Compare real member views and JSON with broker observations. Break a
  connection, then recover it. Check that a refusal drops stale data.
* Test revocation, replay, changed terms, invalid data, fake terminal
  controls and a missing approval against successful controls. Verify
  that opening a tool cannot issue a lease, spend NCU or publish a file.
* Keep `--demo` entirely isolated from credentials, network, persistent
  state and worker processes. Simulated people and assignments exercise
  the UI only. Live per-machine attribution requires
  [RFC-0010](0010-machine-availability.md) evidence.

## 6. Reviewing an owner-device request

A managed draft belongs to one home account, one pinned controller,
one immutable set of enrolled devices and one exact RFC-0020 template.
Keep it outside the legacy submission inbox. A terminal that cannot read
the managed version must refuse the request. Never translate it to a
legacy manifest, even for a single local writer.

The owner needs to see the actual identities and generations, input
range and model, runtime pins, artifact destination and license, deadlines,
exposure to other parties, spending limits and the distinction between
a quote and a limit. A missing limit or an unknown current permission
cannot authorize a launch. Require a separate on-device decision before
a machine offers work. A host-wide grant to install or configure software
does not confer either authority.

Opening the review has no side effect. The owner may reject the proposal
or leave it pending. Expiry and rejection are terminal for that proposal.
An approval for execution requires the admission protocol in
[RFC-0020 §6](0020-managed-assignments.md#6-admission-of-a-live-owner-job).
Until available, end the flow at review, show that admission is disabled,
and never offer an action that could be mistaken for submission. A tool
can neither confirm a decision nor refresh its scope. A missing receipt
after a write means the owner must reconcile the original request.

## 7. Planning work on the owner's machines

### One export, one purpose

A console may emit a version 3 planning summary for a single intended
reader. Keep versions 1 and 2 unchanged. Accept only the version, integer
UTC seconds `observed_at` and `expires_at`, and one typed `planning`
object. Give each export a new random 128-bit reference. A capacity
reader cannot request a draft. A draft reader cannot choose a machine,
inspect another job, publish, receive a member key or spend a balance.
Never mix planning with live, stop, job, legacy proposal or decision data.

Use the existing private, create-once, at most 4096 byte summary files.
Reject invalid times, overlong windows, unexpected fields or enum values,
inconsistent counts and references other than 32 lower-case hexadecimal
characters. Recheck time on every call. Pin an MCP session to the entire
validated export and its expiry. Replacing or expiring that file ends the
grant. A detached copy cannot be recalled. No human-readable field from
a job, user-supplied label, path, prompt, result, host, account, balance,
endpoint, GPU identifier or arbitrary command belongs in this interface.

| Purpose | Extra tools besides `hearth_capabilities` | Maximum lifetime |
| --- | --- | --- |
| Setup | `hearth_get_setup` (no arguments) | 900 seconds |
| Capacity | `hearth_get_capacity` (no arguments) | 45 seconds |
| Owner proposal | `hearth_prepare` (template reference), `hearth_get_draft` (draft reference) | 900 seconds |
| Private job totals (§8) | `hearth_list_jobs`, `hearth_get_job`, `hearth_changes` | 900 seconds |

`--brief` exposes just one no-argument read. Use the same structured values
for standard input and MCP. No tool writes a file or starts a service.
Use the existing single-job and stop observations for subsequent progress.
A historical start, a finished attempt, a provisional delivery, a verified
shard, an NCU posting and an open publication are distinct events.

### Setup and observation

Let the owner choose a local profile or inspect compatibility from an
offline command catalog. Report only enumerated missing prerequisites and
next actions for the controller, worker and console. Distinguish a legacy
build, missing configuration, missing execution registration, incompatible
runtime, unverified host enforcement and intake off. An owner must grant
any configuration changes separately under RFC-0014. Do not invent a
running service or an absent GPU from an offline check.

A capacity observation covers only the owner's explicit selection under
[RFC-0020 §7](0020-managed-assignments.md#7-preflight-for-an-owner-selection).
Return aggregate counts, a measurement time and expiry. Never call an
unobserved machine free or a known empty selection a communication failure.
No observation can reserve a slot or qualify a host.

### Detached proposals

For a single fixed template, the owner chooses the exact inventory and
devices. Verify the owner and pinned controller, then seal the original
inputs, fresh references and deadline under a separate local purpose.
Keep this record private. The seal is not a manifest or order signature.
Use a separate inbox namespace from ordinary drafts. Never accept a
returned template or changed selector from the reader.

The tool returns the same pending reference on repeated preparation.
It may disclose aggregate counts, the generation and audit quote and
the possibility of extra scores. Unknown duration, budget or bond stays
unknown. It must explicitly report no submission or reservation. Require
owner review against the original sealed record. An expired or rejected
record cannot advance even if the reader kept a detached copy. Changing
any input requires a fresh review. Refusing a proposal is a local,
one-way, idempotent owner action. Neither presence of the file nor an
agent's response opens admission.

A proposal uses one inventory salt on this installation. Commit its
references, seal and lifetime locally before writing the original in
the private inbox. Install only a complete, synchronized file and
never replace an existing one. A failed export may be retried with
the original inputs and a new output path, under the same profile
revision. Preserve the original deadline. A rejection or an expiry
observed by the owner console is terminal, including after a clock
rollback or restart. An observation may remember expiry locally.
An earlier detached export describes only the instant of export.
Neither it nor a reader can modify the owner's record.

## 8. Observing a private job

### Owner console

Open a private job only with its exact ID and pinned owner profile.
An explicit job or review takes precedence over the initial view
preference and all automatic choices in §1. For an inaccessible target,
clear its details and indicate that it is unavailable. Do not substitute
a different proposal or experiment. A failed initial read supplies no
count. A later loss of a private controller clears its page, including
the device view. Show the interruption until a fresh read succeeds.
A membership overview may retain an explicitly dated observation only
while it is still scoped to that same member and broker.

The shard list and device map of a private job use a single authenticated
[RFC-0020 page](0020-managed-assignments.md#34-private-preview-and-observation).
Toggle between them without a separate query. Label the page bounds and
keep totals job-wide. Group the last attempt on this page by exact target
and generation. Include rows without any assignment. A device missing
from the rows has no observed attempt on this page. That says nothing
about its availability or other work. A reservation, an assignment,
a reported start and a returned attempt are distinct. Neither a stop
request nor a permit deadline proves that execution ended.

### An optional counts-only view

Keep the version 1 single-job export as the default. With an explicit
`managed handoff --detail`, project the same private job into one
`managed_progress` snapshot under §7, without a separate job object.
Use a fresh opaque reference as the only job ID in responses. Reject a
controller time more than ten seconds from the owner's clock. Count
the 900-second lifetime from the earlier time. Use integer UTC seconds
and no automatic renewal. Never include a real job or device ID, a
row, proof, location, text, cost, signature or key.

Return job-wide totals for queued, held, pending independent audit,
expired without an audit and exhausted shards, plus whether the order
was expired at observation. Require a positive total equal to the sum
of these five disjoint counts. Only receipts count as received, including
those whose independent audit window expired. Held includes return
pending and says nothing about current GPU use. Count pending audit as
open in the ordinary progress fields. Report zero verified and audited,
no settlement, no publication and no artifact. Require owner review
for any expired audit, exhaustion or an expired order with outstanding
unreceived work.
Otherwise wait for progress or independent audit.

Only the capabilities, list, exact get and changes reads of §3 are
available. Bind the cursor to the aggregate as well as the reference.
A match reports no change to this fixed observation. A fresh export is
needed to see a later controller state. The brief view returns the same
job. None of these observations proves an audit or makes a result
available for download.

With [RFC-0020 §4.1](0020-managed-assignments.md#41-no-independent-score-by-the-deadline),
include `audit_expired` only when positive. Preserve the old snapshot
and reply shapes at zero. Older detailed readers must reject a new
field they cannot interpret. A timed-out receipt stays in the detailed
`received` count and moves from `open` to `failed` in both projections.
The default export keeps only the ordinary progress fields. Never infer
a failure reason from it. Label expired results unverified in the owner
console and the detailed brief.
The reader receives no individual deadline or reason to publish,
settle, retry or start work. The observation remains a snapshot.
