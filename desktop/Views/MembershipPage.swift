import SwiftUI

struct MembershipPage: View {
    let tool: Tool
    @State var session = MembershipSession()

    var body: some View {
        @Bindable var form = session
        Panel {
            Label("Join a known Guild", systemImage: "person.badge.plus").font(.title2.bold())
            Text("Prepare files locally. No connection, submission or GPU sharing.")
                .fixedSize(horizontal: false, vertical: true)
            if let review = session.review {
                ReviewApplication(tool: tool, review: review, session: session)
                    .task(id: review.reference) {
                        while !Task.isCancelled {
                            session.tick(.now)
                            try? await Task.sleep(for: .seconds(1))
                        }
                    }
            } else if session.saved {
                Label("Signed application saved", systemImage: "checkmark.circle").font(.headline)
                Text("Send only hearth-application.json to your operator through a private authenticated channel. Keep the identity file yourself. The operator must still check your identity.")
                    .fixedSize(horizontal: false, vertical: true)
                Button("Clear fields") { session.clear() }
            } else {
                Picker("Membership task", selection: $form.step) {
                    Text("Prepare an application").tag(MembershipSession.Step.prepare)
                    Text("Check a decision").tag(MembershipSession.Step.verify)
                }.pickerStyle(.segmented).labelsHidden()
                MembershipFields(session: session)
                HStack {
                    Button(session.step == .prepare ? "Review application" : "Verify both files") {
                        session.check(tool)
                    }.buttonStyle(.borderedProminent).disabled(!session.ready)
                    Button("Clear fields") { session.clear() }
                    if session.pending != nil { ProgressView().controlSize(.small) }
                }
                if let result = session.outcome {
                    DecisionSummary(reply: result)
                }
                if let problem = session.problem {
                    switch problem {
                    case .expired:
                        Text("Time changed or the review expired. Review a new application.")
                    case .unknownSave:
                        Text("Save not confirmed. Check the destination before trying again. Existing files are preserved.")
                    case .invalid:
                        Text("Could not verify the information. Check the files, permissions and public keys.")
                    }
                }
            }
        }
        .disabled(session.pending != nil)
        .onDisappear { session.clear() }
        .onReceive(NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.willSleepNotification)) { _ in
            session.clear()
        }
    }
}

private struct MembershipFields: View {
    @Bindable var session: MembershipSession

    var body: some View {
        Text("Use your existing identity file. If you lost it, contact the operator. Check each public key independently. Never paste a private key.")
            .fixedSize(horizontal: false, vertical: true)
        HStack {
            Button("Choose private identity") {
                if let file = choose("Choose your private member identity. The Rust command reads the key locally.") {
                    session.reset()
                    session.input.resetAudience()
                    session.input.identity = file
                }
            }
            if session.input.identity != nil { Label("Identity selected", systemImage: "checkmark") }
        }
        Grid(alignment: .leading) {
            GridRow {
                Text("Your Guild domain")
                TextField("east.example", text: $session.input.home.domain)
            }
            GridRow {
                Text("Home broker public key")
                SecureField("ed25519:…", text: $session.input.home.key)
            }
        }.textFieldStyle(.roundedBorder).autocorrectionDisabled()
        if session.step == .prepare {
            PartnerFields(input: $session.input)
                .disabled(session.input.identity == nil || !session.input.home.valid)
        } else {
            Text("Select the application you signed and the separate reply from your operator.")
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Button("Signed application") {
                    if let file = choose("Choose the original signed application.") { session.application = file }
                }
                if session.application != nil { Label("Selected file", systemImage: "checkmark").labelStyle(.iconOnly) }
                Button("Operator decision") {
                    if let file = choose("Choose the operator’s signed reply.") { session.decision = file }
                }
                if session.decision != nil { Label("Selected file", systemImage: "checkmark").labelStyle(.iconOnly) }
            }
        }
    }

    private func choose(_ message: LocalizedStringResource) -> URL? {
        let panel = NSOpenPanel()
        panel.message = String(localized: message)
        panel.resolvesAliases = false
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        return panel.runModal() == .OK ? panel.url : nil
    }
}

private struct PartnerFields: View {
    @Binding var input: MemberInput

    var body: some View {
        Text("List every partner, including partnerships that are closing.")
            .fixedSize(horizontal: false, vertical: true)
        Toggle("The operator confirmed there are no partners", isOn: $input.confirmedEmpty)
            .disabled(!input.partners.isEmpty)
        ForEach($input.partners) { $partner in
            HStack {
                TextField("Partner domain", text: $partner.guild.domain)
                SecureField("Partner public key", text: $partner.guild.key)
                Button {
                    let id = partner.id
                    input.partners.removeAll { $0.id == id }
                } label: {
                    Label("Remove partner", systemImage: "minus.circle")
                }.labelStyle(.iconOnly)
            }.textFieldStyle(.roundedBorder).autocorrectionDisabled()
        }
        Button("Add partner") { input.partners.append(.init()) }
            .disabled(input.confirmedEmpty || input.partners.count >= 32)
        if input.identity != nil && input.home.valid && (input.confirmedEmpty || !input.partners.isEmpty),
           (try? input.payload(plan: true)) == nil {
            Text("Check every domain and key. Remove duplicates. For lists over 8 KiB use the CLI without omitting anyone.")
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}
