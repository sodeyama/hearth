import SwiftUI
import UniformTypeIdentifiers

struct InvitationPanel: View {
    let tool: Tool
    @State private var review: InvitationReview
    @State private var picking = false

    init(tool: Tool, review: InvitationReview = InvitationReview()) {
        self.tool = tool
        _review = State(initialValue: review)
    }

    var body: some View {
        Panel {
            Label("Check a signed invitation", systemImage: "envelope.open").font(.title2.bold())
            Text("Use public keys checked separately with both operators. Never enter a private key.")
                .fixedSize(horizontal: false, vertical: true)
            Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 10) {
                GridRow {
                    Text("Your Guild domain")
                    TextField("east.example", text: $review.input.guild)
                }
                GridRow {
                    Text("Your broker public key")
                    SecureField("ed25519:…", text: $review.input.localKey)
                }
                GridRow {
                    Text("Other broker public key")
                    SecureField("ed25519:…", text: $review.input.peerKey)
                }
            }.textFieldStyle(.roundedBorder).autocorrectionDisabled()
            HStack {
                Button("Choose invitation file…") { picking = true }.buttonStyle(.borderedProminent)
                    .disabled(!review.input.ready || review.checking)
                Button("Clear fields") { clear() }
                if review.checking { ProgressView().controlSize(.small) }
            }
            if review.rejected {
                Label("Could not verify. Check the file, domain, keys and clock.", systemImage: "exclamationmark.triangle")
            }
            Label("Only this file is checked. No connection, approval or permission to run work.",
                  systemImage: "doc.text.magnifyingglass")
                .foregroundStyle(.primary.opacity(0.8)).fixedSize(horizontal: false, vertical: true)
        }
        .fileImporter(isPresented: $picking, allowedContentTypes: [.json]) { result in
            guard let file = try? result.get() else { return }
            review.review { [tool] pins in try await tool.inspectInvitation(file, input: pins) }
        }
        .onDisappear { clear() }
        if let report = review.report, let phase = review.phase {
            InvitationEvidence(report: report, phase: phase)
                .task(id: report.inspected) {
                    while !Task.isCancelled {
                        review.tick(.now)
                        try? await Task.sleep(for: .seconds(1))
                    }
                }
        }
    }

    private func clear() {
        review.reset()
        review.input = InvitationInput()
    }
}

private struct InvitationEvidence: View {
    let report: InvitationReport
    let phase: InvitationReport.Phase

    private var status: LocalizedStringKey {
        switch phase {
        case .pending: "Waiting for approvals"
        case .agreed: "Approved by both · Waiting for confirmations"
        case .active: "Both confirmations recorded"
        case .closed: "Ended by an operator"
        case .expired: "Activation deadline passed"
        }
    }

    var body: some View {
        Panel {
            Label(status, systemImage: "doc.badge.clock").font(.title3.bold())
            HStack(alignment: .top, spacing: 22) {
                party(report.local, title: "Your Guild")
                Divider()
                party(report.peer, title: "Other Guild")
            }.fixedSize(horizontal: false, vertical: true)
            Divider()
            LabeledContent("Invitation reference") {
                Text(verbatim: report.reference).font(.caption.monospaced()).textSelection(.enabled)
            }
            LabeledContent("File checked", value: timestamp(report.inspected))
            LabeledContent("Activation deadline", value: timestamp(report.expires))
        }
    }

    private func timestamp(_ value: Int64) -> String {
        Date(timeIntervalSince1970: Double(value)).formatted(date: .numeric, time: .standard)
    }

    private func party(_ party: InvitationReport.Party, title: LocalizedStringKey) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(title).bold()
                Text(party.side == "initiator" ? "Sender" : "Recipient")
                    .font(.caption).padding(.horizontal, 7).padding(.vertical, 3)
                    .background(.primary.opacity(0.08), in: Capsule())
            }
            Text(verbatim: party.domain).font(.headline).textSelection(.enabled)
            Text(verbatim: party.origin).textSelection(.enabled)
            Text(party.approved ? "Approval recorded" : "No approval recorded")
            Text(party.confirmed ? "Confirmation recorded" : "No confirmation recorded")
            if party.ended { Text("End recorded").bold() }
            Text("Key fingerprint · SHA-256").font(.caption.bold()).foregroundStyle(.primary.opacity(0.8))
            Text(verbatim: party.fingerprint).font(.caption.monospaced()).textSelection(.enabled)
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}
