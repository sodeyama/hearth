import SwiftUI

struct WriterToggle: View {
    let link: GuildLink
    let offer: Advertisement

    var body: some View {
        let selected = link.roster.entries.contains(where: { $0.id == offer.id })
        Button {
            link.choose(offer)
        } label: {
            Label(selected ? "Remove from draft" : "Add to draft", systemImage: selected ? "minus.circle" : "plus.circle")
        }
        .disabled(!selected && (!link.roster.permits(offer) || link.roster.lost))
    }
}

struct WriterCount: View {
    let link: GuildLink
    let openDraft: (() -> Void)?

    var body: some View {
        let selected = link.currentWriters()
        if link.roster.lost || (selected.isEmpty && !link.roster.entries.isEmpty) {
            HStack {
                Label("A choice expired or changed. Select the full list again.", systemImage: "clock")
                Spacer()
                Button("Clear selection") { link.clearWriters() }
            }
        } else if !selected.isEmpty {
            HStack {
                Label("\(selected.count) selected", systemImage: "person.2").bold()
                Spacer()
                Button("Clear selection") { link.clearWriters() }
                if let openDraft { Button("Open experiments", action: openDraft) }
            }
            ForEach(selected) { row in
                HStack {
                    Text(verbatim: row.owner.member).font(.callout.monospaced()).textSelection(.enabled)
                    Spacer()
                    Text(row.disclosure.free ? "Free" : "Busy").foregroundStyle(.secondary)
                    WriterToggle(link: link, offer: row)
                }
            }
            Text("Only members are selected. Their devices are not reserved.")
                .font(.callout).foregroundStyle(.secondary)
        }
    }
}

struct MemberPicker: View {
    let session: DesktopSession
    let template: RolloutReview
    private var link: GuildLink { session.guild }
    @State private var draft: MemberDraft?
    @State private var work: Task<Void, Never>?
    @State private var failed = false

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1)) { _ in
            VStack(alignment: .leading, spacing: 12) {
                if link.connected, link.destination?.privateControl == true {
                    let choices = link.currentWriters()
                    let complete = !choices.isEmpty && link.roster.validCount(for: template.request.mode)
                    if let account = link.view?.inventory?.owner {
                        LabeledContent("Connected member") { Text(verbatim: account).font(.callout.monospaced()) }
                    }
                    WriterCount(link: link, openDraft: nil)
                    if !complete {
                        Text(template.request.mode == .named
                             ? "Select exactly one other member on Network."
                             : "Select 1 to 32 other members on Network.")
                    }
                    if let draft, draft.current(in: link, template: template) {
                        MemberReview(link: link, template: template, approved: draft)
                    } else {
                        HStack {
                            Button("Recheck writers and prepare draft") { prepare() }
                                .disabled(!complete || work != nil)
                            if work != nil { ProgressView().controlSize(.small) }
                        }
                        if failed {
                            Text("Check the author, broker pin and live offers. No draft was saved.")
                                .foregroundStyle(.secondary)
                        }
                    }
                } else {
                    Text("Connect a pinned profile on Network to select members.")
                }
            }
        }
        .onDisappear { work?.cancel(); work = nil }
    }

    private func prepare() {
        guard work == nil else { return }
        failed = false
        work = Task {
            let result = try? await link.memberDraft(template, tool: session.tool)
            guard !Task.isCancelled else { return }
            draft = result
            failed = result == nil
            work = nil
        }
    }
}

struct MemberReview: View {
    let link: GuildLink
    let template: RolloutReview
    let approved: MemberDraft

    var body: some View {
        Label("Unsigned member list", systemImage: "person.2.badge.gearshape").font(.headline)
        Text("Verify the member and Guild keys independently. The candidates have no permission to start.")
        ForEach(approved.receipt.draft.assignment.writers, id: \.member) { row in
            VStack(alignment: .leading, spacing: 5) {
                Text(verbatim: row.member).bold()
                Text(verbatim: row.key)
                Text(verbatim: row.guild.domain + "  " + row.guild.key)
            }.font(.caption.monospaced()).textSelection(.enabled)
        }
        Text("No external scoring Guilds. Eligibility and audit staffing are unconfirmed.")
            .foregroundStyle(.secondary)
        DraftExport(file: approved.file, template: false) {
            approved.current(in: link, template: template)
        }
    }
}
