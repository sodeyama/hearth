import SwiftUI

extension Experiment {
    var progress: Double { Double(shards.verified) / max(1, Double(shards.total)) }

    var stage: LocalizedStringKey {
        switch state {
        case .open: "In progress"
        case .cancelling: "Cancelling"
        case .closed: "Closed"
        }
    }

    var publication: LocalizedStringKey {
        switch escrow.status {
        case .settled: "Publication confirmed by Guild"
        case .forfeited: "Escrow forfeited"
        case .released: "Escrow returned without output"
        case .locked where escrow.problem: "Publication needs review"
        case .locked where escrow.reported: "Reported · awaiting confirmation"
        case .locked where artifact_ready: "Publication due"
        case .locked: "Escrow locked"
        }
    }
}

struct Activity: View {
    let session: DesktopSession
    private var guild: GuildLink { session.guild }
    let results: Bool
    @State private var opened = Set<String>()
    @State private var query = ""

    var body: some View {
        if let jobs = guild.view?.jobs {
            if jobs.isEmpty {
                ContentUnavailableView("No submitted experiments", systemImage: "flask",
                                       description: Text("This account has no job records."))
            } else {
                HStack {
                    Text("\(jobs.count) experiments").font(.headline)
                    Spacer()
                    TextField("Filter by ID", text: $query).frame(maxWidth: 230)
                }
                ForEach(jobs.filter { query.isEmpty || $0.id.contains(query.lowercased()) }) { job in
                    Panel {
                        HStack {
                            Text(verbatim: job.id).font(.body.monospaced().bold()).textSelection(.enabled)
                            Spacer()
                            Text(job.stage).fontWeight(.semibold)
                        }
                        if results { result(job) } else { progress(job) }
                        DisclosureGroup("Details", isExpanded: Binding(
                            get: { opened.contains(job.id) },
                            set: { expand in
                                if expand { opened.insert(job.id) } else { opened.remove(job.id) }
                            }
                        )) {
                            VStack(alignment: .leading, spacing: 8) {
                                Text("Submitted \(job.submitted_at)").textSelection(.enabled)
                                Text("Interrupted attempts: \(job.given_up)")
                                Text("The member feed does not identify the assigned writer.")
                                Text("Verification and audit do not establish that every answer is correct.")
                            }.frame(maxWidth: .infinity, alignment: .leading)
                                .foregroundStyle(.secondary).padding(.top, 6)
                        }
                    }
                }
            }
        } else {
            Unobserved(guild: guild, symbol: results ? "checkmark.seal" : "flask")
        }
    }

    @ViewBuilder
    private func progress(_ job: Experiment) -> some View {
        ProgressView(value: job.progress)
            .accessibilityLabel("Verified shards")
        HStack(spacing: 24) {
            Text("Verified \(job.shards.verified)/\(job.shards.total)").bold()
            Text("Audited \(job.shards.audited)")
            Text("Open \(job.shards.open)")
            Text("Failed \(job.shards.failed)")
        }.monospacedDigit()
        if job.shards.doubtful > 0 {
            Label("Needs review: \(job.shards.doubtful)", systemImage: "exclamationmark.triangle")
                .foregroundStyle(.orange)
        }
    }

    @ViewBuilder
    private func result(_ job: Experiment) -> some View {
        HStack {
            Label(job.artifact_ready ? "Artifact ready" : "No artifact ready",
                  systemImage: job.artifact_ready ? "doc.badge.checkmark" : "doc")
            Spacer()
            Text("Audited \(job.shards.audited) of \(job.shards.verified) verified")
        }
        SaveResult(session: session, job: job)
        Divider()
        Label(job.publication, systemImage: "globe").fontWeight(.semibold)
        if job.escrow.status == .locked, let deadline = job.escrow.deadline {
            Text("Publication deadline \(deadline)").textSelection(.enabled)
        }
        if job.escrow.problem {
            Text("Check the publication record before taking further action.").foregroundStyle(.orange)
        }
    }
}

struct Unobserved: View {
    let guild: GuildLink
    let symbol: String

    var body: some View {
        if guild.loading {
            ProgressView()
        } else {
            ContentUnavailableView(guild.connected ? "Read unavailable" : "No member connection",
                                   systemImage: symbol,
                                   description: Text(guild.connected
                                       ? "Check the identity, broker and connection."
                                       : "Connect a console profile to read your account."))
        }
    }
}

struct Ledger: View {
    let guild: GuildLink

    var body: some View {
        if let credit = guild.view?.credit {
            Panel {
                Text("Member account").font(.headline)
                HStack {
                    number("Balance", credit.balance_ncu)
                    Spacer()
                    number("Reserved", credit.reserved_ncu)
                    Spacer()
                    VStack(alignment: .leading) {
                        Text("Open cases").foregroundStyle(.secondary)
                        Text("\(credit.open_cases)").font(.title2.monospacedDigit().bold())
                    }
                }
                if credit.suspended { Label("Account suspended", systemImage: "lock") }
                Text("NCU tracks contributions within a Guild. It cannot be transferred or cashed out.")
                    .foregroundStyle(.secondary)
            }
            Panel {
                Label("Experiment escrow", systemImage: "lock.doc").font(.headline)
                if let jobs = guild.view?.jobs {
                    if jobs.isEmpty { Text("No experiment escrow records.") }
                    ForEach(jobs) { job in
                        Divider()
                        HStack {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(verbatim: job.id).font(.callout.monospaced()).textSelection(.enabled)
                                Text(job.publication).foregroundStyle(.secondary)
                            }
                            Spacer()
                            amount(job.escrow.locked_ncu)
                        }
                    }
                } else { Text("Escrow observations unavailable.") }
                Text("Original escrow amounts only. Worker payments and inter-Guild balances are separate records.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        } else { Unobserved(guild: guild, symbol: "book.closed") }
    }

    private func number(_ title: LocalizedStringKey, _ ncu: Double) -> some View {
        VStack(alignment: .leading) {
            Text(title).foregroundStyle(.secondary)
            amount(ncu).font(.title2.bold())
        }
    }

    private func amount(_ ncu: Double) -> some View {
        Text("\(ncu, format: .number.precision(.fractionLength(2...8))) NCU").monospacedDigit()
    }
}
