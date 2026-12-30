# Hearth for Mac — first invitation trial

**Design target.** The [desktop development build](desktop.md) covers
local profile review and stopping. The invitation trial still needs
independent participants and supported execution hosts. The
[two-Guild guide](two-guilds.md) describes what the CLI can do today. This plan
does not change how a broker grants leases or settles an account.

The first users are members of two research groups who know each other. One
person may take different roles on different jobs. Anyone can join a group
without offering their Mac. Only the owner of a Mac can turn on its worker.

## The three people to design for

### Jo offers an idle laptop

Jo uses an Apple silicon MacBook for work during the day. Jo opens Hearth,
accepts an invitation from the operator of Studio and checks what the other
group will see. The worker stays off. Jo allows an approved MLX runtime and
model for math rollouts from a named collaborator, on AC power, while away,
from 22:00 to 06:00, for at most two hours per day. Jo reviews these conditions
and turns on one slot.

* **Success.** The menu bar explains whether the Mac is waiting, computing or
  sending a result, who may use it and why the next job can or cannot start.
  Jo can finish just the current shard, or interrupt it immediately. Both
  actions stop new work. Jo can still follow an already saved delivery through
  audit and payment without starting another computation.
* **Failure.** Joining, changing a schedule, waking the laptop or receiving an
  invitation starts work without consent. An unapproved model runs, another
  member gets a turn, or someone can override a manual stop remotely.

### Ren requests a small experiment

Ren uses an Apple silicon Mac mini and joins Circle, a Guild that can audit the
job. From the list of members Ren selects Jo in Studio. Ren picks the public
math example below and checks the intended writer, required auditors, cost,
escrow, license and publication deadline before submitting.

* **Success.** When Jo is away from the network the request waits for Jo. Ren
  can see the reason. With Jo available, Ren can follow the assigned shard,
  distinguish evidence of model use from correct answers, download the verified
  file and check its digest. After uploading the file Ren reports the revision
  and can tell when publication has been confirmed and the escrow settled.
* **Failure.** Selecting one writer causes anyone else to generate the answers,
  including a local worker. A saved result is shown as paid, a closed job as
  ready to download before its digest exists, or a report as confirmed.

For a second run Ren explicitly chooses automatic assignment and allows a
second writer. If Jo is unavailable, only that other writer may take over.
Stopping a worker and cancelling a request are separate actions. A cancellation
preserves the obligations for work already in hand.

### Sam operates Circle

Sam runs Circle's broker on an Apple silicon Mac on a private network. Sam
checks Ren's handle and public key, approves membership and agrees with the
operator of Studio on peering. Sam reviews the kinds of work, outstanding
leases and the maximum each side is willing to be owed. Sam can decline a
new invitation or close an existing relationship.

* **Success.** Members can tell whether they have joined, whether the two
  Guilds are connected and whether a particular shard may be lent. Sam can
  explain a blocked request and resolve it without editing a database. Closing
  stops new leases while both sides finish deliveries, accounts and publication
  checks. The signed history remains available after disconnection.
* **Failure.** A discovery advert grants access, one approval exposes a new
  shared job, two devices count as two auditors for the same person, or
  removing a peer loses an outstanding obligation.

## Two different trials

| Trial | Setup | Evidence of success |
| --- | --- | --- |
| Connection | Two people, one Apple silicon Mac each, separate Guilds with no other members | Discover, invite, approve, inspect the information each allowed, stop and reconnect. Attempt to lend a generation shard. Show the missing local auditors. No foreign lease or payment. |
| Computation | Two known Guilds with eligible members, MLX on at least two different physical Macs | Run the example in each direction. Record where generation and scoring actually took place. Recover from an interruption in each of computation, delivery and audit. Repeating a sync never pays twice. |

For generation, the requesting Guild needs three eligible members besides the
requester. When sending a local text out for scoring, exclude its writer too.
Count separate members with compatible offers in the last day, applying the
per-shard exclusions in [RFC-0008 §4.1](rfcs/0008-work-between-guilds.md#41-which-shards).
An offer from yesterday does not establish that the Mac is online now. Test
identities can exercise these rules but cannot establish independent control
of the machines or substitute for a trial with people.

## A small, checkable job

Use a fixed revision of Qwen2.5-0.5B-Instruct and 12 public GSM-Hard questions,
four completions per question, as in the [GPU test](../crates/hearth-daemon/tests/two_guilds_gpu_tests.rs).
Use one shard, `rl.rollout`, MLX, numeric answer labels and likelihood auditing
at 100%. Pin the runtime, model revision and **subset** digest. A fresh worker
must be able to obtain the exact subset. The cached test fixture alone cannot
establish that. Choose an approved open license and a public destination.

1. Check all 48 distinct item/rollout pairs and the digest of the assembled
   file against the requesting broker. Do not require two runs or two chips to
   generate identical text.
2. Show the audit outcome separately from the number of numeric answers that
   passed. A verified shard can contain wrong answers.
3. At a quote of 0.20 NCU, show 0.20 for generation and 0.40 for two full
   scores in an ordinary successful run. Distinguish escrow and any extra
   adjudication from that estimate. Measure the cost of doing it locally too.
4. Reconcile one entry per decided delivery with the working Guild's records.
   Compare the publication, its license, revision and digest with the claim.
   A local stand-in tests the check only. Record actual publication separately.

## The network is the starting screen

Open on a map of the two Guilds. Show only the members and machines the
viewer may see. The connection between Circle and Studio means the brokers
have agreed to exchange work. Show the eligibility of the requesting Guild
separately, so a connected pair can still explain why a request must wait.

Keep a searchable member list below the map. Both views select the same
person and open the same details. Show offered memory, free slots and when
the information was last confirmed. Compare past throughput only for the
same workload. An expired offer must disappear from the available count.

Place the requester's active experiment next to the map. Show the last
confirmed writer and shard. For a split experiment, open a table of shards
by writer, including unassigned work. A disconnected view must say
which information is historical. A highlighted machine on the map does
not select a writer for a new request. Make the requester choose explicitly.

| View | Question |
| --- | --- |
| Network | Who is available, and where did my experiment last run? |
| This Mac | Who can use it, under what conditions, and how do I stop it? |
| Experiments | Who may write, who is running each shard, and what is waiting? |
| Results | What passed audit, what can I download, and is publication confirmed? |
| Trust and ledger | What evidence supports a payment, and what is still pending? |

Keep the owner's stop controls in the menu bar from every view. A person
following an experiment must be able to stop contributing without leaving
that experiment or cancelling the request.

## Before building the app

The [membership and invitation proposal](rfcs/0009-membership-and-invitations.md)
defines who can join a Guild and when an invitation becomes an agreement.
The [availability proposal](rfcs/0010-machine-availability.md) separates a
machine's last offer from the assignments its worker has actually started.
The [assignment proposal](rfcs/0011-scoped-assignments.md) specifies who
can see and run a job when the requester selects particular writers.

Give two first-time users the same network view without a walkthrough.
Start each trial with the worker off and no writer chosen for the new job.
Ask each person to request work from Jo alone, stop their own contribution
from the menu bar while in another view and find a delivery awaiting payment.
Then ask who can see the request, what happens if Jo goes offline, and what
survives each kind of stop. Record mistakes and repeat the test after
revising the screens.

Keep separate evidence for the screen trial, a real worker stopping on a Mac,
the two-machine connection and the two-Guild experiment. None demonstrates
readiness to accept work from strangers.
