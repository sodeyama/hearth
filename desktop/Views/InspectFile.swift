import SwiftUI
import UniformTypeIdentifiers

struct InspectFile: View {
    let tool: Tool
    @State private var quote: Estimate?
    @State private var checking = false
    @State private var refused = false

    var body: some View {
        Panel {
            HStack {
                Label("Inspect an experiment", systemImage: "doc.text.magnifyingglass").font(.headline)
                Spacer()
                Button("Choose TOML file") { inspect() }.disabled(checking)
            }
            if let quote {
                Grid(alignment: .leading, horizontalSpacing: 20, verticalSpacing: 10) {
                    GridRow {
                        Text("Workload")
                        Text(verbatim: quote.primitive).font(.body.monospaced())
                        Text(verbatim: quote.license)
                    }
                    GridRow {
                        Text("Estimate")
                        Text("\(quote.shards) shards")
                        Text("\(quote.estimated_ncu, format: .number.precision(.fractionLength(2...8))) NCU")
                            .monospacedDigit().bold()
                    }
                }
                Text(quote.peers ? "Peer sharing requested" : "Local Guild only")
                Text("The estimate is not a spending limit. Validation does not submit work or reserve slots.")
                    .foregroundStyle(.secondary)
            } else if checking {
                ProgressView().controlSize(.small)
            } else if refused {
                Label("The file could not be validated. Check the manifest with the CLI.",
                      systemImage: "exclamationmark.triangle")
            } else {
                Text("Check a local definition and estimate its cost without submitting it.")
                    .foregroundStyle(.secondary)
            }
        }
    }

    private func inspect() {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        panel.allowedContentTypes = [UTType(filenameExtension: "toml") ?? .data]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        quote = nil
        checking = true
        refused = false
        Task {
            quote = try? await tool.validateFile(url)
            refused = quote == nil
            checking = false
        }
    }
}
