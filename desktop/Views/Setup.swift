import SwiftUI

extension Role {
    var title: LocalizedStringKey {
        switch self {
        case .controller: "Controller"
        case .worker: "Compute worker"
        case .console: "Console"
        }
    }

    var detail: LocalizedStringKey {
        switch self {
        case .controller: "Keep the queue and ledger here when you run a Guild."
        case .worker: "Prepare this Mac to contribute. Sharing stays off."
        case .console: "Follow experiments and view your Guild from this Mac."
        }
    }

    var symbol: String {
        switch self {
        case .controller: "server.rack"
        case .worker: "cpu"
        case .console: "display"
        }
    }
}

struct Panel<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 14) { content }
            .frame(maxWidth: .infinity, alignment: .leading).padding(20)
            .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 14))
            .overlay(RoundedRectangle(cornerRadius: 14).stroke(.secondary.opacity(0.18)))
    }
}

struct SetupRoles: View {
    let session: DesktopSession
    @State private var roles: Set<Role> = [.console]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Set up this Mac").font(.title.bold())
            Text("We couldn’t read this profile. Check its name above, or prepare a new one. Existing settings will never be overwritten here.")
                .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
        Panel {
            Text("Choose one or more roles").font(.headline)
            ForEach([Role.console, .worker, .controller], id: \.self) { role in
                Button {
                    if roles.contains(role) { roles.remove(role) } else { roles.insert(role) }
                } label: {
                    HStack(spacing: 14) {
                        Image(systemName: role.symbol).font(.title2).frame(width: 32)
                        VStack(alignment: .leading, spacing: 4) {
                            Text(role.title).font(.headline)
                            Text(role.detail).foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer()
                        Image(systemName: roles.contains(role) ? "checkmark.circle.fill" : "circle")
                            .font(.title2).foregroundStyle(roles.contains(role) ? Color.accentColor : .secondary)
                    }.padding(14).contentShape(Rectangle())
                        .background(.orange.opacity(roles.contains(role) ? 0.09 : 0.0),
                                    in: RoundedRectangle(cornerRadius: 10))
                }
                .buttonStyle(.plain).accessibilityAddTraits(roles.contains(role) ? .isSelected : [])
                .disabled(session.preparing || session.saving)
            }
            Divider()
            HStack {
                Label("No service will start.", systemImage: "lock")
                    .foregroundStyle(.secondary)
                Spacer()
                Button("Review setup") {
                    let selection = roles
                    Task { await session.prepare(selection) }
                }.buttonStyle(.borderedProminent)
                    .disabled(roles.isEmpty || session.preparing || session.saving || session.proposed != nil)
            }
        }
    }
}

struct ReviewPlan: View {
    let session: DesktopSession
    let plan: Preview

    var body: some View {
        Panel {
            Label("Review local changes", systemImage: "checklist").font(.title2.bold())
            LabeledContent("Profile") { Text(verbatim: plan.profile.name).bold() }
            LabeledContent("Current revision") { Text(verbatim: String(plan.revision)) }
            LabeledContent("Roles") {
                HStack {
                    ForEach(plan.intent.roles, id: \.self) { role in
                        Label(role.title, systemImage: role.symbol)
                    }
                }
            }
            ForEach(plan.intent.changes) { edit in
                Divider()
                LabeledContent(edit.key.title) {
                    Text(verbatim: "\(edit.before?.display ?? "—")  →  \(edit.after.display)")
                        .font(.callout.monospaced()).fixedSize(horizontal: false, vertical: true)
                }
            }
            Divider()
            Group {
                LabeledContent("Installation") { Text(verbatim: plan.intent.target) }
                LabeledContent("Request ID") { Text(verbatim: plan.id) }
            }.font(.callout.monospaced()).textSelection(.enabled)
            Text("Saving keeps sharing off. Membership, services and machine enrollment are separate steps.")
                .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            TimelineView(.periodic(from: .now, by: 1)) { tick in
                HStack {
                    if tick.date >= plan.expiry {
                        Text("Review expired. Make a new plan.").foregroundStyle(.orange)
                    } else {
                        Text("Review by \(plan.expiry, style: .time)").foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("Cancel") { session.discard() }
                    Button("Save on this Mac") { Task { await session.save(plan) } }
                        .buttonStyle(.borderedProminent)
                        .disabled(tick.date >= plan.expiry || session.saving || session.proposed != nil)
                }
            }
        }
    }
}

struct ChangeStatus: View {
    let session: DesktopSession

    var body: some View {
        if session.preparing || session.saving {
            HStack {
                ProgressView().controlSize(.small)
                Text(session.saving ? "Checking the saved profile…" : "Checking the plan…")
            }
        } else if let result = session.change {
            switch result {
            case .saved(let revision):
                Label("Saved revision \(revision) with sharing off.", systemImage: "checkmark.circle.fill")
                    .foregroundStyle(.green)
            case .refused:
                Text("No valid plan. Refresh and check the name, access and current revision.")
                    .foregroundStyle(.orange)
            case .uncertain(let id):
                Panel {
                    Label("Save not confirmed. Check the operation before retrying.", systemImage: "exclamationmark.triangle")
                    Text(verbatim: id).font(.callout.monospaced()).textSelection(.enabled)
                }
            }
        }
    }
}
