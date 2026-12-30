# RFC-0028 — An owner console for Apple silicon

**Internal trial** · builds on [profile changes](0014-cli-setup.md),
[the local stop](0017-local-stop.md), [member views](0012-terminal-and-agents.md)
and [capacity](0022-viewer-capacity.md).

This is a second client of the installed command contract. It has no
broker endpoints of its own. Keep the first trial local to an owner on
an Apple silicon Mac. It does not establish that a host can safely take
work, or replace the [trials with people](../mac-invitation.md).

## 1. One owner, one selection

The app opens a network view. The dashboard and menu bar share a single
selected local profile. Opening another view, closing the window, quitting
or relaunching never starts, stops, installs or removes a service. Closing
the window leaves the menu available. Never assume a missing profile is
safe to overwrite. A fresh installation shows how to prepare roles and
starts with sharing off. There are no sample members in this app.

Invoke the bundled Rust command by absolute path, with fixed operations,
a validated profile and an explicit home. Never run a shell, read a key
in the UI, inherit a broker override or follow links from a job. Do not
try another command on PATH if the helper is absent or incompatible.
Bound the bytes and duration of a call. Only act on a complete recognized
reply from a successful child. Keep raw errors, keys, plans and member data
out of logs, persistent UI state and crash messages. A different profile
is not an OS isolation boundary.

Diagnose locally at launch. Contact a saved member destination only
after an explicit choice. Discard replies to old selections and end
refresh on disconnect, switch or exit. Mark stale observations, including
on wake. Never count historical observations as free capacity. Failure
of a remote read cannot block the local stop.

## 2. Local owner actions

* Prepare roles at revision zero or change a fixed subset of worker
  preferences on a known revision. Review the Rust diff including the
  exact target, roles, request, changes and expiry. Submit those same
  bytes on a separate owner action. Reject a superseded or expired
  preview. Leave requests requiring separate approval to the trusted
  local CLI. Confirm a save with a new diagnosis. Saved preferences
  confer no consent, schedule, reservation or power guarantee.
* Allow the owner to finish the current unit or stop now on this Mac.
  Show the profile and effect before committing. Keep one request ID
  for retries and observation of the same choice. An emergency takes
  precedence over a pending finish. Do not send an unlock, change a
  remote machine or cancel a submitted experiment. Closing intake,
  latching a lock and observing process exit are distinct facts.
  Never claim an exit from a timeout or a missing process observation.

A lost reply to a write means the outcome is unknown. Read back evidence
before offering a new attempt. No automatic retry of a write.

### Prepare a fixed runtime on this Mac

Expose `hearth setup mlx status`, `plan` and `prepare` with an explicit
profile in the complete help. Advertise `mlx_preparation_version` 1.
Only a local owner can do this. No agent socket, remote machine, job,
template, URL, script, package choice or model can request an install.
The console can prepare the MLX runtime built into its Rust helper.
It never adds it to an allowlist or enables a worker. No configuration
revision, reservation, enrollment, approval, exposure, model download,
experiment or NCU changes as a result.

* Inspect an existing profile with a worker role. Use its default,
  private worker directory. Keep custom roots on the existing operator
  path. Signed-in users sharing an OS account have the same authority.
  Reject aliases, overlapping roots or an unsafe private directory.
  Check the host and free space without installing or contacting a
  service. Report unsupported hosts, unavailable prerequisites, an
  earlier complete preparation and an uncertain or failed attempt
  separately. A two GiB free-space floor for a new preparation is a
  guard, never a prediction of maximum space.
* On Apple silicon require the local operator's trusted Homebrew `uv`
  at its fixed location. Show the installer digest, runtime reference,
  minimum free space, download and sandbox probe before confirmation.
  Bind the plan to the installation, profile, storage, current revision,
  worker generation, reference, installer, request, build and deadline.
  Recompute it and require the exact plan and its confirmation digest.
  A changed selection, stale preview or different machine cannot apply it.
  A review authorizes starting a single attempt before expiry.
* Record the attempt first. Do not hold the settings database open for
  writing across a download or wait on the local stop path. At most one
  coordinator can prepare a profile at a time. Run with a fixed program,
  arguments and restricted environment. Keep credentials, user package
  settings, inherited search paths and child output out. Use the same
  pinned Python, wheel-only installation with required hashes, driver
  and backend as RFC-0003. Use a fresh private directory per attempt.
  Never replace a configured runtime, follow a supplied directory link
  or delete another attempt to recover.
* Require a successful fixed local probe in the worker sandbox and
  verify the prepared files. Recheck the target before recording success.
  Only a completed preparation for the same worker storage and runtime
  can be reused. A past check says nothing about a future launch.
  A missing marker, incomplete files, a failed probe or a stale reply
  cannot make a worker eligible. Replaying a started request may read
  its outcome but cannot begin a second download. A lost coordinator
  can leave private, unselected files. Show uncertainty, never report a
  process exit from a missing lock, and require a new deliberate review
  for another attempt. No automatic cleanup or retry.

Test the unmodified and stale plans, low space, an unavailable installer,
unsafe destinations, competing prepares, lost replies, interrupted
attempts, changed contents, reuse and a real sandbox probe. A successful
UI test must compare the selected profile and revision to the Rust
reply and keep stop controls usable while preparation is running.

## 3. Five views

| View | Visible evidence |
| --- | --- |
| Network | A local profile, registered devices and the member's expiring slot directory. Select a writer to inspect an offer without submitting work. |
| This Mac | Roles, intake, supervisor, effective settings, missing restrictions and reasons a worker cannot start. |
| Experiments | Individual jobs, shard states and assignment evidence when available. A proposal and a submitted job are separate. |
| Results | Verification, audit, file readiness and publication evidence for the same job. |
| Trust and ledger | The member balance, commitments and open cases. Escrow and inter-Guild credit are separate from payment. |

A view with no evidence says what is missing. A device registration alone
proves neither availability nor assignment. Do not infer a writer from
a directory row or turn a named choice into open distribution. A local
record of publication is not evidence of independent public retrieval.

### Owner observations

While the owner is viewing this Mac, read only aggregate host signals.
Show external power, thermal state, elapsed time since input, total
memory, the Metal recommended working set, memory pressure events and a recent
CPU load sample.
Never collect events, identify a foreground app, upload these readings
or persist them. A missing value remains unknown. Silence tells us nothing
about memory pressure. Reject interrupted CPU samples and discontinuities
in the counters.

Compare the saved fixed-offset schedule, power condition, thermal
threshold, CPU threshold and daily allowance against available evidence.
The day of an overnight window is the day on which it starts. Endpoints
are start-inclusive and end-exclusive. Redraw after a clock change or
wake. A missing idle policy, daily usage counter or enforcement proof
stays unresolved. A favorable local observation never overrides a manual
stop or allows computation. A GPU utilization limit, power budget or
guaranteed shutdown time cannot be inferred from these values.

### Owner-initiated files

Accept only an explicit selection of a declarative manifest for local
validation. Show the Rust estimate, primitive, shard count, licensing
and sharing intent. Never launch a worker, execute the file or submit
an experiment as a side effect. A validated draft grants no permission.

For a closed job with a ready artifact, the connected member may choose
a new local file. Pin the selected profile, revision, destination and
job ID. Recheck membership settings and the own-job view before download.
Let the Rust client stream and verify the digest inside a fresh private
directory at the chosen location. Expose the completed file only after
success and a final selection check. Do not replace a file or follow
a pre-existing partial name. Discard a failed transfer. This is a
download only. Publication, independent confirmation and payment are
separate actions.

### Unsigned experiments

Build a draft from the same offline `hearth rollout` command in the
terminal and the app. Read the catalog from the bundled helper. The
initial catalog is the two checked-in GSM-Hard generation experiments.
Keep the dataset revision, digest, item count, model revision, runtime
digests, verifier, reward field, minimum memory and price together.
An owner selects a model, an approved open license, a public repository,
a name, a handle, a Guild, answers per prompt, token limit and shard
size. Require an explicit distribution choice. Reject unknown fields
and out-of-range values. Do not fetch a dataset or execute a script.

* For the whole local Guild produce an ordinary v1alpha1 manifest with
  peers disabled. Validate the exact generated bytes. Compare the quote
  with `hearth validate` and show the template's spot-check rate.
* For one named member or an explicit automatic roster generate only
  a v1alpha2 input to [the member picker](0022-viewer-capacity.md).
  Require likelihood auditing of every shard. A template has no writers
  and must fail ordinary validation. Only `hearth network draft` can
  complete this selection in the app. Recheck the exact slots against
  the connected profile and compare the returned member and Guild pins
  and order to the reviewed choices. Never strip assignment terms to
  produce a runnable ordinary job. A slot is not a device pin.
* Calculate the answer count with widened arithmetic. Use the ordinary
  Rust estimate for v1alpha1 and the all-shards likelihood quote for
  v1alpha2. Show writing and audit separately. Extra scoring can change
  the cost. The broker sets collateral. A local quote grants no credit,
  enforces no budget and promises no number of eligible participants.

Keep intermediate files private. Show the template, scope, publication
terms and exact output before a separate save to a new file. Editing,
switching profiles or losing the relevant member connection invalidates
a pending review. A private unsigned file can be reviewed again offline.
Do not sign a job, reserve a slot, submit work or report publication.

## 4. Trial criteria

Use a new temporary home and actual bundled commands. Check refusal of
invalid or switched profiles, incomplete replies, stale edits and
overlapping stops. Exercise the menu with a closed window and the worker
offline. Compare local settings and member reads with the CLI. Check a
disconnected controller, an expired offer, a worker without a verified
stop bound and a result waiting for settlement. Run the UI in both
appearances at the minimum supported window size.

This trial ships no background agent, automatic enrollment, unlock,
automatic publication or managed intake. Distribution signing, hardware
certification and an independently observed trial are separate gates.
