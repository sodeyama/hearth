import SwiftUI

struct RolloutSummary: View {
    let session: DesktopSession
    let review: RolloutReview

    var body: some View {
        Divider()
        HStack {
            Text(review.request.mode.title).font(.headline)
            Spacer()
            Text("\(review.cost.shards) shards")
            Text("\(review.reply.quote.answers) answers").fontWeight(.semibold)
        }
        HStack(spacing: 22) {
            amount("Writing", review.cost.writing_ncu)
            amount("Audit", review.cost.audit_ncu)
            amount("Estimate", review.cost.estimated_ncu)
        }
        Text("Audit rate \(review.reply.quote.audit_rate, format: .percent). Extra scoring can change the total.")
        Text("The broker determines escrow. This estimate sets no budget and guarantees no capacity.")
            .foregroundStyle(.secondary)
        if review.request.mode != .guild {
            MemberPicker(session: session, template: review).id(session.guild.roster.revision)
            DisclosureGroup("Save the template without writers") {
                DraftExport(file: review.file, template: true)
            }
        } else {
            DraftExport(file: review.file, template: false)
        }
    }

    private func amount(_ label: LocalizedStringKey, _ value: Double) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label).font(.callout).foregroundStyle(.secondary)
            Text("\(value, format: .number.precision(.fractionLength(2...8))) NCU")
                .font(.headline.monospacedDigit())
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct DraftExport: View {
    let file: DraftFile
    let template: Bool
    var current: () -> Bool = { true }
    @State private var notice: LocalizedStringKey?
    private var name: String {
        "hearth-\(file.digest.prefix(12))" + (template ? ".template.toml" : ".hearth.toml")
    }

    var body: some View {
        DisclosureGroup("Review the exact TOML") {
            Text(verbatim: String(decoding: file.data, as: UTF8.self))
                .font(.callout.monospaced()).textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 10)
        }
        Text(verbatim: "SHA-256 " + file.digest).font(.caption.monospaced()).textSelection(.enabled)
        HStack {
            Text(verbatim: name).font(.caption.monospaced())
            Spacer()
            Button(template ? "Save template" : "Save unsigned draft") { save() }
        }
        if let notice { Text(notice) }
    }

    private func save() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = false
        panel.prompt = String(localized: "Save here")
        panel.message = String(localized: "Choose a folder for \(name). Existing files are preserved.")
        guard current(), panel.runModal() == .OK, let folder = panel.url, current() else { return }
        do {
            try file.save(to: folder.appending(path: name))
            notice = "Saved locally. No job was submitted."
        } catch {
            notice = "Could not save. Choose a different folder or check access."
        }
    }
}
