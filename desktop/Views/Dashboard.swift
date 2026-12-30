import SwiftUI

enum SectionID: String, CaseIterable, Identifiable {
    case network, host, experiments, results, ledger
    var id: Self { self }

    var title: LocalizedStringKey {
        switch self {
        case .network: "Network"
        case .host: "This Mac"
        case .experiments: "Experiments"
        case .results: "Results"
        case .ledger: "Trust and ledger"
        }
    }

    var symbol: String {
        switch self {
        case .network: "point.3.connected.trianglepath.dotted"
        case .host: "desktopcomputer"
        case .experiments: "flask"
        case .results: "checkmark.seal"
        case .ledger: "book.closed"
        }
    }
}

struct Dashboard: View {
    let session: DesktopSession
    @State private var selection = SectionID.network
    @State private var name = ""
    @State private var detail: SectionID?

    init(session: DesktopSession, initial: SectionID = .network) {
        self.session = session
        _selection = State(initialValue: initial)
    }

    var body: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 6) {
                Label("Hearth", systemImage: "flame.fill").font(.title.bold())
                    .padding([.leading, .bottom], 12).foregroundStyle(.orange)
                ForEach(SectionID.allCases) { page in
                    Button { detail = nil; selection = page } label: {
                        Label(page.title, systemImage: page.symbol)
                            .fontWeight(page == selection ? .semibold : .regular)
                            .padding(11).frame(maxWidth: .infinity, alignment: .leading)
                            .background(.orange.opacity(page == selection ? 0.16 : 0),
                                        in: RoundedRectangle(cornerRadius: 9))
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(page == selection ? .isSelected : [])
                }
                Spacer()
                StopPanel(session: session).padding(8)
            }.padding(16).frame(width: 276).background(.thinMaterial)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    HStack {
                        Text(selection.title).font(.largeTitle.bold())
                        Spacer()
                        HStack {
                            TextField("Local profile", text: $name).frame(width: 140)
                                .onSubmit { switchProfile() }
                            Button("Use") { switchProfile() }
                                .disabled((try? Profile(name)) == nil || name == session.profile.name)
                            Button { Task { await session.refresh() } } label: {
                                Label("Refresh", systemImage: "arrow.clockwise")
                            }.labelStyle(.iconOnly)
                        }.disabled(session.sending != nil)
                    }
                    HStack(spacing: 8) {
                        Label("Local profile", systemImage: "person.crop.circle")
                            .foregroundStyle(.secondary)
                        Text(verbatim: session.profile.name).font(.body.monospaced().bold())
                        if name != session.profile.name {
                            Text("Edits above are not active.").foregroundStyle(.orange)
                        }
                        if (selection == .network || selection == .ledger) && session.ready && session.preview == nil {
                            Spacer()
                            Button { detail = detail == selection ? nil : selection } label: {
                                if detail == selection {
                                    Label(selection == .network ? "Back to network" : "Back to ledger",
                                          systemImage: "arrow.left")
                                } else if selection == .network {
                                    Label("Membership, invitations and LAN", systemImage: "envelope")
                                } else {
                                    Label("Try provider limits", systemImage: "slider.horizontal.3")
                                }
                            }
                        }
                    }
                    ChangeStatus(session: session)
                    if selection == .experiments && session.ready && session.preview == nil {
                        NewRollout(session: session).id(session.profile)
                        InspectFile(tool: session.tool).id(session.profile)
                    }
                    if !session.ready {
                        Text("A compatible bundled command is required.")
                        Button("Check again") { Task { await session.start() } }
                    } else if let plan = session.preview {
                        ReviewPlan(session: session, plan: plan)
                    } else if selection == .network && detail == .network {
                        InvitationWorkspace(session: session).id(session.profile)
                    } else if selection == .ledger && detail == .ledger {
                        ProviderLimits(tool: session.tool).id(session.profile)
                    } else if let row = session.diagnosis {
                        if selection != .host {
                            GuildBar(session: session, row: row)
                        }
                        if selection == .network {
                            NetworkView(session: session, row: row) { selection = .experiments }
                        }
                        if selection == .host, let worker = row.worker {
                            WorkerSettings(session: session, row: row)
                                .id("\(row.profile)-\(row.target)-\(row.revision)")
                            WorkerReport(worker: worker, sharing: session.sharing)
                        }
                        if selection == .host {
                            ForEach(row.checks.filter { $0.role != .worker }) { role in
                                GroupBox {
                                    VStack(alignment: .leading, spacing: 8) {
                                        Label(role.role.title, systemImage: role.role.symbol).font(.headline)
                                        Text(role.guidance)
                                        if !role.missing.isEmpty {
                                            Text(verbatim: role.missing.joined(separator: "  "))
                                                .foregroundStyle(.secondary).textSelection(.enabled)
                                        }
                                    }.padding(10).frame(maxWidth: .infinity, alignment: .leading)
                                }
                            }
                        } else if selection == .experiments || selection == .results {
                            Activity(session: session, results: selection == .results).id(session.profile)
                        } else if selection == .ledger {
                            Ledger(guild: session.guild)
                        }
                    } else if session.refreshing && session.observedAt == nil {
                        ProgressView()
                    } else {
                        SetupRoles(session: session).id(session.profile)
                    }
                }.padding(32).frame(maxWidth: .infinity, alignment: .leading)
            }.background(Color(nsColor: .windowBackgroundColor))
        }
        .frame(minWidth: 940, minHeight: 620)
        .tint(Color(red: 0.76, green: 0.29, blue: 0.14))
        .onAppear { name = session.profile.name }
        .onChange(of: session.profile) { detail = nil }
        .onDisappear {
            session.nearby.stop()
            detail = nil
            session.rolloutForm = nil
            session.guild.disconnect()
        }
    }

    private func switchProfile() {
        guard let profile = try? Profile(name) else { return }
        Task { await session.select(profile) }
    }
}
