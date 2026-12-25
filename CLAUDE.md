# Hearth

A federated compute commons without tokens, in Rust. Read `README.md` for the current state and `docs/rfcs/` for the design. Where an RFC and the code differ, one of them is a bug.

## Invariants

A change that weakens one of these is wrong even if every test passes.

1. **Open artifacts only.** Results are published under an approved open license, or the escrow is forfeited.
2. **Accountable federation, not anonymity.** Everyone who acts has a verifiable handle that a Guild vouches for.
3. **No tokens.** NCU cannot be transferred. Positive balances decay; debt does not.
4. **Loosely coupled work only.** `rl.rollout`, `data.synth`, `eval.shard`, `train.local_step`.
5. **No arbitrary code on workers.** Digest-pinned runtimes and declarative manifests, never scripts from a job.

## Where Things Belong

- Rules about credit, escrow, and agreement live in `hearth-core` as pure functions. `hearth-daemon` adds storage and timing and does not restate them.
- `hearth-client` holds what the broker and its clients must agree on.
- Changes to the protocol start as an RFC, or as an amendment to one.
- Before adding a role to the protocol, write down what someone in it gains by staying silent, by holding on to their work, and by handing in something broken. Each answer becomes an attack to test.
- Do not trust input because it came from the broker: a worker checks a lease again before acting on it.

## Working on It

- Everything in the repository is in English: code, comments, documents, and commit messages.
- `scripts/check.sh` has to pass before each commit, and `scripts/check.sh --commits main` before a pull request. Run `--msrv` when dependencies or language features change.
- `scripts/smoke.sh` runs a complete job through the real binaries. CI has no GPU, so run `scripts/smoke.sh --gpu` after changing a runner, a verifier, or how results are checked. Run it on Apple silicon and on an NVIDIA GPU if the change affects both.
- One commit is one logical change that passes on its own. Messages follow `type(scope): subject` and explain why.
- Before asking to merge a change to a runner, an audit, or the broker, have it reviewed once by someone who has not seen it, with the RFCs and the question who could lose or cheat. Tests written by the author of a change share its blind spots. If their findings change the design, have it reviewed again.
- Ask the reviewer to compare the sections of the RFC that the change implements with the code, one sentence at a time.
- Large features are stacked pull requests. Merge them in order with merge commits, because squashing breaks the ones on top.
- The README status table says what works today. Update it in the same pull request, and never describe planned features as existing.

## Testing

- Every invariant needs a test for the attack, not only for the normal case.
- A test that something is blocked also shows that it works without the block. Otherwise it may pass for the wrong reason.
- Test a request that changes something with a third party who sends it again, byte for byte, before and after it has had its effect. Also let the copy come first, from someone who hangs up halfway.
- Test a defense against forged answers with every form an answer can take: a refusal, a success, a redirect, one that is too long, and one that cannot be read.
- After changing the path that a request or an answer takes, test that the limits that applied before still do.
- Test a limit that all members share with one member who uses it up.
- Broker tests inject time and dice instead of sleeping.
- Test a limit on a size with the largest value that an honest peer can produce.
- Test a limit that uses a time window with an attacker who waits for the window to pass, and with an honest worker who fails now and then.
- Test a rule about trust with someone who earns it with cheap work and spends it on expensive work, and with one who hands in everything before the first verdict.
- Test an audit rule with a worker who makes many texts and hands in those that pass, and with one who mixes cheap work with honest work.
- Test a rule that depends on an audit where none comes to a verdict: the requester has no credit left or cancels the job, or the Guild has three members.
- A loop in a broker test that waits for a state has a bound on its number of rounds.
- After changing the broker's queries or indexes, measure them with 10,000 open shards.
- Collect real model outputs before deciding a rule that interprets them. Invented examples miss what models do, such as using `####` for headings or stopping mid-sentence.
