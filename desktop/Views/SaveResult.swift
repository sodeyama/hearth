import SwiftUI

struct SaveResult: View {
    let session: DesktopSession
    let job: Experiment
    @State private var notice: LocalizedStringKey?
    private var link: GuildLink { session.guild }
    private var filename: String { "hearth-\(job.id).jsonl" }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Button { chooseFolder() } label: {
                    Label("Download and verify", systemImage: "arrow.down.circle")
                }
                .disabled(!job.artifact_ready || job.state != .closed || link.transfer != nil || !link.connected)
                if link.transfer?.job == job.id { ProgressView().controlSize(.small) }
                Text(verbatim: filename).font(.caption.monospaced()).textSelection(.enabled)
            }
            if let notice { Text(notice).font(.callout) }
        }
    }

    private func chooseFolder() {
        guard let target = link.destination, link.connected else { return }
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.allowsMultipleSelection = false
        panel.prompt = String(localized: "Save here")
        panel.message = String(localized: "Choose a folder for \(filename). Existing files are preserved.")
        guard panel.runModal() == .OK, let folder = panel.url,
              target == link.destination, link.connected else { return }
        let path = folder.appending(path: filename)
        notice = nil
        Task {
            guard target == link.destination else { return }
            do {
                try await link.fetch(job, into: path, tool: session.tool)
                notice = "Downloaded. Rust verified the file digest."
            } catch {
                notice = "Download not saved. Check the connection and choose a folder without that filename."
            }
        }
    }
}
