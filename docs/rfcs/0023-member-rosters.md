# RFC-0023 — Approving a finite set of writers

- **Status** Isolated preparation and verification. No submission route.
- **Extends** [RFC-0011](0011-scoped-assignments.md) §2.
- **Related** [RFC-0020](0020-managed-assignments.md) and [RFC-0022](0022-viewer-capacity.md).

## 1. Keep the three cases distinct

A requester can keep an existing job on the old protocol, commit to a
private set of their own devices, or name other members. Each case has a
different strict parser. Never retry a failed parse with broader semantics.

Preserve the existing job encoding and verification for the first two
cases, including the mandatory device commitment for own-machine jobs.
For this trial accept only the following third case.

- Read at most 65,536 bytes of UTF-8 TOML for `hearth/v1alpha2`. Apply
  RFC-0020 workload, cost and artifact checks, with likelihood auditing
  on every shard. Require finite positive pricing and a finite estimate.
- In `scheduling.assignment` require `mode` and `writers`. No `peers`,
  `device_scope`, target or machine selector. Reject unknown fields.
  A `named` request specifies exactly one other member. An `automatic`
  request specifies one through 32 other members. Either can name a
  different home member explicitly. A poll by anyone else has no effect.
- Use the full RFC-0011 Account for each writer. Keep the registered
  spelling. Reject repeated keys and ASCII case variants of the same
  handle even across Guilds, including the requester. This follows the
  conservative identity comparison already used for audit independence.
  A listed member may not delegate again.
- The optional `score_guilds` array defaults to empty. Accept at most eight
  distinct non-home Guilds. This permits consideration for scoring local
  work only. It never selects a writer or an auditor. For a foreign
  writer use the home auditors from RFC-0008.
- Bind a domain to a single pinned broker key and vice versa throughout
  the document and requester. No member key can double as a broker key.
  A Guild can appear both as host of a writer and as an approved scoring
  destination. Each authorization still requires its own entry.
- Resolve the roster from independently verified member and broker keys
  before approval. Directory labels, opaque slot references, adverts and
  the addresses on invitations cannot substitute for pins. The offline
  parser checks consistency. It makes no membership or capacity assertion.

## 2. Two signatures and one unchanged file

A tool without secrets can prepare the exact manifest and ask for a review
using the full public requester Account. Preview its contents, requester,
all writers and scoring permissions, every operator, the disclosure to
eligible auditors, fixed inputs and runtimes, shard count, memory request,
writing and audit estimates, license, publication destination and deadline.
A third score, a dispute or a new audit can change the total cost. The
estimate reserves no credit. The final artifact is public. A writer or an
auditor receiving the full manifest may see the whole roster.

Use the RFC-0002 job ID with home domain, exact registered requester ID
and original file bytes. Do not trim a newline, reorder fields or serialize
a parsed manifest back to TOML. Construct a review statement containing
the requester Account, job ID and lowercase SHA-256 of those bytes.
Its payload has the domain `hearth/scoped/review/v1` and the following
length-prefixed fields in order, using the RFC-0020 Account encoding.

1. Requester's home domain, broker key, member ID and member key.
2. Job ID and manifest digest, both written as lowercase hexadecimal.

The confirmation reference is SHA-256 of that payload. A person reviews
the complete preview and confirms the entire reference with a separate
signing command and their independently pinned home key. Re-read the
manifest once and use that same buffer for validation and both signatures.
Require the signing identity and key to match the reviewer. Sign the
unaltered RFC-0002 manifest payload and the review statement separately.
The latter binds the broker key and exact requester to the former. This
prevents authorizing a different controller at the same domain even if the
legacy job ID is identical.

Create a private JSON envelope with `version = 1`, `review` (the versioned
signed statement) and `manifest_signature`. Keep the original manifest in
a separate file. Apply the strict 16 KiB record bound from RFC-0021 and
never overwrite an existing file. Verify both signatures, exact version,
recomputed review and manifest against the independently supplied
requester Account. A key inside the envelope cannot establish that pin.
Do not infer who operated a signing key or copy it into an agent account.

## 3. Boundaries and tests

A verified envelope proves what the requester signed. It gives no
authority to submit, publish, read a private queue, reserve a GPU, spend
NCU or start work. Keep it out of all existing submission APIs. Before
any later submission require a fresh authenticated requester session for
the same Account, duplicate and replacement checks, current membership
and eligibility, broker and provider consent, a scoped account proof and
per-shard audit, publication and credit checks. Do not delegate via the
legacy peer path. A replacement changes the job ID if any file byte
changes. Check all prior obligations before replacing or cancelling a job.

Test the old format and own-device subset independently. Reject an empty
list, 33 writers, nine scoring Guilds, repeated identities, invalid mode,
changed public keys, legacy flags, device choices, unsupported workloads,
unknown fields, an agent's unsigned draft, a different submitter and
post-approval edits. Check both boundary sizes, a local writer and a
foreign writer, independent scoring permission, operator substitution at
the same domain and two files differing by just a trailing newline.
