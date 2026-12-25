# RFC-0005: Checking Publications

- **Status:** Draft
- **Author:** [@sodeyama](https://github.com/sodeyama)
- **Created:** 2026-12-23
- **Amends:** [RFC-0001](0001-protocol.md) §5, [RFC-0002](0002-single-guild-broker.md) §6
- **Amended by:** [RFC-0008](0008-work-between-guilds.md) (the Guild of a worker checks as well)
- **Scope:** How a broker finds out by itself whether an artifact was published as promised

---

## 1. Problem Statement

The Openness Escrow is what makes Hearth a commons: whoever draws compute gets the collateral back only for a public result. So far the last step depended on a person. A Guild operator had to open the publish target, compare digests and licenses, and run `hearthd publication confirm`. An operator who is away delays every requester, and one who confirms without looking turns the mandate into a formality.

RFC-0001 §5 says that automated verifiers do this. Three things were missing: a manifest could name a target that no program can find, a report did not say which file to look at, and nothing defined what happens when a host does not answer.

---

## 2. Publish Targets

`artifact.publish_target` has to name one repository or record. Anything else makes the manifest invalid, because a job whose target cannot be checked would cost its requester the collateral in the end.

| Target | Also written as | Checked by the broker |
| :--- | :--- | :--- |
| `hf://datasets/<owner>/<name>` | `https://huggingface.co/datasets/…` | Yes |
| `hf://<owner>/<name>` (a model) | `https://huggingface.co/…` | Yes |
| `github://<owner>/<name>` | `https://github.com/…` | Yes |
| `zenodo://<record>` | `https://zenodo.org/records/…` | No, by an operator |

Generated text belongs in a dataset repository. `hf://<owner>/<name>` without `datasets/` is a model repository, as everywhere else on the hub.

---

## 3. Reports

A requester reports a publication with three values:

```json
{"revision": "960448f73503112d4226baeb8eb41d3fb5ae2506", "path": "data/artifact.jsonl", "sha256": "…"}
```

- `revision` is the full commit hash on Hugging Face and GitHub. Branches and tags can move, so they are refused.
- `path` is new. It names the file within the repository. Parts consist of ASCII letters, digits, `.`, `_`, and `-`, and do not start with a dot.
- `sha256` has to equal the digest of the artifact that the broker assembled, as before.

A requester may replace a report until the deadline. A copy of the earlier one does not bring it back ([RFC-0002](0002-single-guild-broker.md) §7.1).

---

## 4. The Check

The broker starts to check a report as soon as it arrives. It uses no account, because the point is that anyone can read the artifact. All of these have to hold:

1. **The repository is public.** It is not private, disabled, or gated. A gated repository lets its owner choose who may read it.
2. **The revision is on the default branch.** Both hosts serve the commits of an unmerged pull request under the address of the repository it was opened against. Without this rule, anyone could "publish" to a well-known repository by opening a pull request that nobody accepts.
3. **The license is the one in the manifest.** On Hugging Face, the repository card at that revision has to name it and no other. On GitHub, it is the license that GitHub recognizes at that revision.
4. **The file is the artifact.** The broker downloads it and compares the SHA-256. Digests that a host reports are not used. The download stops when the file gets longer than the artifact.

The broker asks only these two hosts, follows their redirects to the servers that store large files, and uses nothing but HTTPS. It builds addresses only from names that passed the rules of §2 and §3.

---

## 5. What Follows

| Finding | Meaning | Consequence |
| :--- | :--- | :--- |
| Confirmed | All four conditions hold. | The escrow settles as of the time of the report. |
| Refuted | The host answered, and a condition does not hold. | The reason is shown to the requester. The report is checked again. |
| Undecided | The host is unreachable, limits requests, or gives an answer that does not settle the question. | The report is checked again. It waits for as long as it takes. |

**Checking again.** The first repetition comes after a minute. After that, the time between two checks is the age of the report, up to six hours.

**Giving up.** If a check refutes a report that is at least 24 hours old and the deadline has passed, the collateral is forfeited. A refuted report is not held against the requester at once, for two reasons: hosts answer "not found" for repositories that are visible a moment later, and a requester who reports shortly before the deadline should be able to notice that the repository is still private.

This gives a requester who reports in the last minute up to about a day more to make the artifact public. It cannot be extended, because reports are not accepted after the deadline.

**An undecided report never costs collateral.** Otherwise an outage of a host would. The price is that somebody has to look at reports that stay undecided. `hearthd publication list` shows them with the reason.

**The operator has the last word.** `hearthd publication confirm` and `reject` work as before, for hosts that the broker does not check and for cases that it gets wrong. A result that arrives after an operator decided, or after the requester replaced the report, is dropped. `check_publications = false` in the Guild's policy leaves all reports to the operator.

---

## 6. What This Does Not Prove

- **That the artifact stays public.** A requester can delete the repository after the escrow settled. The Guild keeps its own copy, and the manifest's license allows it to publish that copy.
- **That the requester may license it.** The check compares declarations. It does not judge them.
- **Anything about files next to the artifact.** Model cards and documentation are not looked at, except for the license.

---

## 7. Open Questions

1. **Zenodo:** Records are immutable and have a DOI, which makes them the better archive. A record's number is only known once a draft exists. Should a manifest be able to promise "a new record" instead?
2. **Vanishing artifacts:** Should the broker look again after some months, and what should follow if the artifact is gone?
3. **Large artifacts:** A single file is limited to 100 MB on GitHub without LFS. Should a report be able to name several files that form the artifact in order?
4. **Licenses GitHub does not recognize:** `ODC-By` is on our list but not among the licenses GitHub detects, so such reports wait for an operator. Is a file with an SPDX line a good substitute?
