import SwiftUI

struct ReviewApplication: View {
    let tool: Tool
    let review: MembershipReview
    @Bindable var session: MembershipSession

    var body: some View {
        let application = review.application
        let expiry = Date(timeIntervalSince1970: Double(application.expires))
        Divider()
        Text("Check the full audience before signing").font(.headline)
        record("Applicant", application.handle, application.member_key)
        record("Home Guild", application.home.domain, application.home.key)
        if application.audience.isEmpty {
            Text("No partners listed")
        } else {
            ForEach(application.audience, id: \.domain) { peer in
                record("Partner", peer.domain, peer.key)
            }
        }
        HStack {
            Text("Expires")
            Text(expiry, format: .dateTime.year().month().day().hour().minute().second())
        }
        Text("The Guild keeps the signed application, identity, audience and decision even on refusal. If accepted, it keeps account history. Partners may learn your handle and public key.")
            .fixedSize(horizontal: false, vertical: true)
        Text("Public inputs stay public. You must publish results under an approved open license.")
            .fixedSize(horizontal: false, vertical: true)
        Divider()
        Text("Application reference").font(.headline)
        value(review.reference)
        TextField("Enter the full reference after review", text: $session.confirmation)
            .textFieldStyle(.roundedBorder).autocorrectionDisabled()
        Toggle("I checked the recipient and all keys and accept these terms", isOn: $session.acknowledged)
        HStack {
            Button("Sign and save…") { save() }.buttonStyle(.borderedProminent)
                .disabled(!session.canSign)
            Button("Edit application") { session.reset() }
        }
    }

    private func record(_ title: LocalizedStringKey, _ name: String, _ key: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline) {
                Text(title).font(.caption.bold())
                Text(verbatim: name).bold().textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            value(key)
        }
    }

    private func value(_ text: String) -> some View {
        Text(verbatim: text).font(.system(size: 12, design: .monospaced))
            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
    }

    private func save() {
        guard session.canSign else { return }
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = false
        panel.message = String(localized: "Choose a private folder for hearth-application.json. Only the signed application belongs with the operator.")
        panel.prompt = String(localized: "Sign and save")
        guard panel.runModal() == .OK, let folder = panel.url else { return }
        session.save(tool, reference: review.reference,
                     destination: folder.appending(path: "hearth-application.json"))
    }
}

struct DecisionSummary: View {
    let reply: MemberDecision

    var body: some View {
        Divider()
        switch reply.outcome {
        case .approve:
            Label("Approval recorded", systemImage: "checkmark.seal").font(.headline)
        case .decline:
            Label("Refusal recorded", systemImage: "xmark.seal").font(.headline)
        }
        Text(reply.decided, format: .dateTime.year().month().day().hour().minute().second())
        Text("Application reference").font(.caption.bold())
        Text(verbatim: reply.reference).font(.system(size: 12, design: .monospaced))
            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        Text("This signed decision is historical. Confirm current access with the operator. The decision does not enable work or supply auditors.")
            .fixedSize(horizontal: false, vertical: true)
    }
}
