# Hearth Desktop for Apple silicon

**Local development build.** This SwiftUI app uses the same Rust commands
and profile store as your terminal. You can prepare a profile, review
worker preferences and stop a supervised slot. You do not need to start
a broker to inspect this Mac.

## Build and open

Use an Apple silicon Mac running macOS 14 or later with Xcode, a Swift 6
compiler, Python 3 and the [Rust build prerequisites](installation.md#build-from-source).
From the repository root, with the default Cargo target directory, run

```sh
CARGO_BUILD_JOBS=3 nice -n 12 python3 scripts/desktop.py
open target/desktop/Hearth.app
```

The script builds both Rust binaries from the lockfile, checks local
operations in a temporary home, bundles both helpers, then signs and
verifies the app locally. Set `DEVELOPER_DIR` if you use a nonstandard
Xcode installation. Set `HEARTH_BIN_DIR` only when testing with matching
binaries you built separately. Use `--check` for the local command tests
alone. Add `--integration` to exercise a private loopback directory,
a four-shard dry run, verified download and simulated publication with
temporary accounts. No live Guild or model is required. For visual checks
use `--screenshots NEW_DIR`. This includes the integration checks and
renders the Japanese views in private, offscreen windows with test
accounts. A test app runs the same launch delegate, closes the dashboard,
confirms a local stop through the menu's session and checks the lock
with another Rust process. It does not click the system menu bar. The Mac
view contains local hardware observations. Keep the directory outside the
repository. The app is locally signed. The published CLI release does
not include it.

## Select a profile

Start on **Network**. The initial profile is `desk`. Enter the name of
an existing profile and press **Use** to switch. The profile shown below
the title is the active one. The app deliberately ignores connection and
home overrides from the launching shell. It uses the current owner's
default Hearth home and the commands inside the app.

When a profile cannot be read, verify the name and access first. To
prepare a new one, select one or more roles and choose **Review setup**.

* **Console** follows a Guild. Configure your registered identity and
  broker with the [setup guide](setup.md#join-an-existing-guild).
* **Compute worker** stores local restrictions. Pairing a device does
  not enable execution.
* **Controller** prepares the host that holds a Guild queue and ledger.
  Configure and start services separately.

Check the installation, request ID and roles before saving. Only a new
profile at revision zero can be created this way. A separate trusted
review is still required for privileged configuration. If the outcome
is unclear, check `hearth operation status REQUEST_ID --profile desk --json`
before attempting another change.

## Apply to a known Guild

Open **Network → Membership, invitations and LAN → Membership**. The
operator decides who joins. The app only prepares a file or verifies
a decision on your Mac. You can do this without a configured profile.

Start with an [existing identity](introductions.md#apply-as-a-member)
for the chosen Guild. For your first identity use the CLI procedure
there. If you have lost one, contact the operator before doing anything
else. The app never creates a new identity or replaces a lost one.

### Prepare and sign

1. Ask for the home domain, the broker public key and all current
   partners, including ones that are closing. Check each key through an
   independent channel. A nearby code does not identify a Guild.
2. Choose **Prepare an application**. Select your regular private
   identity file (up to 16 KiB). Enter the home domain and broker public
   key. Enter each partner domain and public key. Only check the empty
   list box if the operator confirmed there are no partners. The
   [private input](introductions.md#keep-the-audience-off-the-command-line)
   must fit in 8 KiB. For longer lists use the CLI with all partners.
3. Choose **Review application**. Check the applicant, member key,
   home, every partner key, expiry and conditions. The Guild retains
   this information even if it refuses you. Published results must
   use an approved open license. If something is wrong, edit and
   review again. An earlier reference will no longer work.
4. If you agree, enter the full reference and acknowledge the terms
   yourself. Select **Sign and save…**, choose a private destination and
   confirm. Keep the original. Send only `hearth-application.json` to
   the operator over an authenticated, private channel. If interrupted,
   inspect the destination before trying again. Existing files are
   never overwritten.

### Verify the reply

Select **Check a decision** with your original identity and the
independently checked home domain and public key. Choose your signed
application and the separate operator reply. Select **Verify both files**.
Compare the reference with your original review. A refusal can carry a
valid signature. An approval is a record of the decision at the given
time. [Check current access](#read-a-guild) separately after the operator
has restarted the broker and you have configured the console.

The bundled Rust command handles the private key locally. The app
does not deliver documents, decide membership, add a profile or offer
compute. Joining also does not prove that there are enough independent
auditors. See [the member workflow](rfcs/0031-member-application.md).

## Check an invitation

Choose **Network → Membership, invitations and LAN → Signed file**.
No profile setup or live connection is
required. Enter your Guild domain and both brokers' **public** keys.
Verify each key with the operator through an independent channel before
you select a local JSON file. A key copied from the file itself cannot
tell you who sent it. Never paste a private key.

The app passes the keys over a pipe to its bundled command. Compare the
reference, the two HTTPS origins and the key fingerprints with the other
operator. Each column reflects only the signatures in this copy. Two
approvals still need confirmations. An activation deadline limits the
first activation. Reaching it does not close a confirmed agreement.

Changing an input or leaving this view discards the result. A clock
rollback invalidates it. A saved file may predate a withdrawal. Use the
[operator commands](introductions.md#inspect-end-and-recover) to inspect
current records, approve or end an invitation. This check never enrolls a
member, connects the two Guilds or enables work.

## Find a nearby operator

Both people need a Mac development build. Start on **Network →
Membership, invitations and LAN → Local network**. Opening the page does not
search or advertise. Read the visibility notice first. Only use a
network where both participants agree to be visible.

1. Choose **Wi-Fi** or **Ethernet**. Bonjour can reveal a Mac's host
   name and network address, and that Hearth is running.
2. On one Mac, choose **Announce a code on LAN**. On the other Mac,
   choose **Find codes**. macOS may ask for local network access.
3. Compare the complete code in person. Other people can reuse it.
   A match establishes neither identity nor capacity. If a code is
   missing, check the selected network, the timer and the permission
   on both Macs. A search shows at most 32 distinct codes.
4. Choose **Stop LAN activity** on both Macs. Each action has its own
   90-second timer. Switching views or profiles, closing the window
   or putting the Mac to sleep ends the local action. Cached Bonjour
   records on other devices may take time to disappear.

Use a trusted channel to exchange the file, then [check its
signatures](#check-an-invitation). You can always use the file option
without LAN access. Discovery never imports keys or starts a broker,
submits work or accepts a job. Operators still need to approve and
confirm separately. See the [local discovery contract](rfcs/0029-nearby-invitations.md).

## Try provider limits

In **Trust and ledger**, choose **Try provider limits**. You can use
this view without setting up a profile or connecting to a Guild.
The app sends your example over a private pipe to the bundled
[`hearth scope limits` command](member-rosters.md#check-provider-limits).
This calculation reads no live account and cannot apply terms.

1. Enter the providing Guild, the full member ID of a requester in
   another Guild and a positive price in NCU per shard. Use a decimal
   point and at most 15 characters per amount. Choose 1 to 32 attempts.
2. The two permissions start unchecked. Try the owner's permission for
   this member and the operator's permission for that Guild separately.
   Generation requires both. With the operator box checked, set the
   maximum open count and credit. A blank amount blocks all attempts.
   A zero limit allows repayment only.
3. Expand the ledger to enter prior deliveries, write-offs, what your
   Guild owes and earlier holds with their original limits. Include all
   jobs for this peer. Never paste a private ledger or enter an identity key.
4. Choose **Check limits**. With an empty account, both boxes checked,
   a price of 0.20 NCU, a limit of 0.40 NCU and three open places,
   two of three quotes fit. Lower the count to one and try again.

An edit clears the result. Leaving the view discards the example.
A fit cannot establish actual consent, capacity, available auditors
or permission to work. Use **Back to ledger** to see your own balance.

## Read a Guild

Select **Network**. Check the saved address and choose **Connect**.
Use HTTPS for a remote broker. A literal local loopback address can
use HTTP for development. Keep the member identity on the Mac. Pin the
broker key in the console profile for the directory and device list.
Disconnect, switch profiles or close the dashboard to end polling.
After a clock discrepancy or 45 seconds without a fresh observation, the
last read is marked stale. The directory then shows no available slots.

The map and list show the same offers on the current page. The map
shows up to four, including a selected offer. Search by member or
label. Each owner decides whether to disclose memory. When an offer
expires it stops counting as free, even if the list has not refreshed.
A device registration grants control only. Inspecting a slot does
not reserve it, choose a writer or authorize work.

* **Experiments** shows open, failed, verified and audited counts. The
  member feed does not identify the executing worker. Select a local
  manifest to validate it and see the estimated NCU without submitting.
* **Results** separates job closure, file readiness, publication reports
  and the Guild's escrow decision. For a ready file, choose a folder.
  The Rust command verifies the digest before the app makes the file
  visible and an existing file is never overwritten. Publication remains
  a separate [owner action](../README.md#quickstart).
* **Trust and ledger** shows the member balance, reserved NCU, open cases
  and escrow records. A missing observation cannot establish a zero
  balance. The view does not expose inter-Guild credit or claim that an
  individual worker was paid.

## Create an experiment

In **Experiments**, choose **Create a draft**. Select a pinned model,
check the GSM-Hard input and enter the number of answers per question,
token limit and questions per shard. Supply your own public identity,
Guild, publication destination and open license. Changing models resets
the three numeric fields to the matching defaults.

Choose the [distribution scope](rollouts.md#review-the-quote) explicitly.
**Review estimate** shows generation and audit costs separately. For a
local Guild experiment, inspect the TOML and choose **Save unsigned draft**.
For either member scope, you can save a template offline. A template
without writers cannot be submitted.

### Review specific members

1. On **Network**, connect with the author's profile and a pinned broker
   key. Select an offer on the map or in the list, then choose **Add to
   draft**. Inspecting an offer alone leaves the selection unchanged.
2. Choose **Open experiments**. Draft fields survive switching between
   tabs. Use the connected member's handle and home Guild. Pick **One
   named member** for exactly one writer or **Automatic within a roster**
   for 1 to 32 distinct writers on the current page. Clear a pending
   selection before switching to the whole Guild.
3. Review the estimate. Member scopes require auditing every shard.
   Choose **Recheck writers and prepare draft**. Compare the entire ordered
   list, member and Guild keys with independent records. Inspect the exact
   TOML before saving to a new file. The file identifies members. It
   omits slot IDs and machine labels.

If any selected offer disappears, expires or changes identity, choose
the entire list again. A change from free to busy alone does not remove a
writer. Changing directory pages or disconnecting clears selections.
Switching profiles or closing the dashboard also discards unsaved fields.
Editing a draft requires a fresh review.

The app saves the reviewed bytes privately. It does not check live
eligibility, guarantee audit staffing, reserve devices or spend credit.
See [member rosters](member-rosters.md) for the separate signing step
and current limits on submission.

## Inspect and stop this Mac

Select **This Mac** to compare saved settings with local observations.
The app samples power, heat, CPU load and time since input without reading
events. Memory pressure is unknown until observed. The Metal recommendation
does not measure free memory. These observations stay on this Mac.

Review the changed fields before saving. A schedule uses weekdays
1 through 7, Monday through Sunday, and a fixed UTC offset in minutes.
An overnight interval belongs to the selected start day. Use the CLI for
multiple windows. A zero allowance or an empty schedule allows no hours.
**Managed intake remains off.** This build saves preferences without
enforcing hardware limits, starting MLX or automatically resuming work.

Use the sidebar or the menu bar to stop the selected local worker.

* **Finish current** closes intake and tracks the current supervised
  check to completion.
* **Stop now** latches the local emergency lock and interrupts the
  supervised check. Keep the profile selected until you see the outcome.
  Closing intake alone is no proof of process exit. If a reply is lost,
  repeating the same action in this session reuses the request ID.

If the local status check fails, a stop can still be requested for the
selected profile. Verify the name in the confirmation. A profile known
to have no worker role has no stop controls.

Neither operation cancels an experiment, unlocks the worker or terminates
an independently started CLI process. Closing the window leaves the menu
available. Quitting the app leaves services and local stop decisions intact.
See [local control](rfcs/0017-local-stop.md) and the
[desktop contract](rfcs/0028-desktop.md).
