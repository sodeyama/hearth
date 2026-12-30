import SwiftUI

struct InvitationWorkspace: View {
    let session: DesktopSession
    private enum Page { case membership, invitation, nearby }
    @State private var page = Page.invitation

    var body: some View {
        Picker("Invitation options", selection: $page) {
            Text("Membership").tag(Page.membership)
            Text("Signed file").tag(Page.invitation)
            Text("Local network").tag(Page.nearby)
        }.pickerStyle(.segmented).labelsHidden()
        switch page {
        case .membership:
            MembershipPage(tool: session.tool)
        case .invitation:
            InvitationPanel(tool: session.tool)
        case .nearby:
            NearbyPanel(search: session.nearby)
        }
    }
}

struct NearbyPanel: View {
    let search: NearbySession
    @State private var medium = NearbyRequest.Medium.wifi

    var body: some View {
        Panel {
            HStack {
                Label("Find a nearby operator", systemImage: "network").font(.title2.bold())
                Spacer()
                if search.request != nil {
                    Text("\(search.remaining) s left").monospacedDigit()
                    Button("Stop LAN activity") { search.stop() }
                        .buttonStyle(.borderedProminent)
                }
            }
            Text("Use the same network as the other operator. One person shows a code and the other looks for it.")
                .fixedSize(horizontal: false, vertical: true)
            Label("Bonjour may reveal this Mac’s host name, address and use of Hearth. Stops within 90 seconds.",
                  systemImage: "eye").fixedSize(horizontal: false, vertical: true)
            if let request = search.request {
                Divider()
                HStack {
                    Label(request.medium == .wifi ? "Wi-Fi" : "Ethernet",
                          systemImage: request.medium == .wifi ? "wifi" : "cable.connector")
                    if search.ready { Text(request.code == nil ? "Looking for codes" : "Showing a temporary code") }
                }.font(.headline)
                if !search.ready {
                    HStack {
                        ProgressView().controlSize(.small)
                        Text("Waiting for the local network…")
                    }
                } else if let name = request.code {
                    code(name)
                } else if search.codes.isEmpty {
                    Text("No codes visible. Check the network and the other Mac.")
                } else {
                    Text("Unverified codes · Up to 32").font(.caption.bold())
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 205))], spacing: 10) {
                        ForEach(search.codes, id: \.self) { name in code(name) }
                    }
                }
            } else {
                Picker("Network connection", selection: $medium) {
                    Text("Wi-Fi").tag(NearbyRequest.Medium.wifi)
                    Text("Ethernet").tag(NearbyRequest.Medium.ethernet)
                }.pickerStyle(.segmented)
                HStack {
                    Button { start(.find) } label: {
                        Label("Find codes", systemImage: "magnifyingglass")
                    }
                    Button { start(.announce) } label: {
                        Label("Announce a code on LAN", systemImage: "antenna.radiowaves.left.and.right")
                    }
                }
                if search.unavailable {
                    Label("Discovery stopped. Check network access or use a signed file offline.",
                          systemImage: "exclamationmark.triangle").fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .onDisappear { search.stop() }
        Panel {
            Label("Compare the code in person", systemImage: "person.2").font(.headline)
            Text("Anyone can copy a code. It grants no access. Exchange the file separately and verify both public keys before checking the signed file.")
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func start(_ action: NearbyRequest.Action) {
        search.start(action, on: medium, using: NearbyBonjour())
    }

    private func code(_ name: String) -> some View {
        Text(verbatim: name).font(.title3.monospaced().bold()).lineLimit(1)
            .padding(.vertical, 12).frame(maxWidth: .infinity)
            .background(.teal.opacity(0.13), in: RoundedRectangle(cornerRadius: 8))
    }
}
