import SwiftUI

extension Rollout.Mode {
    var title: LocalizedStringKey {
        switch self {
        case .guild: "Local Guild only"
        case .named: "One named member"
        case .automatic: "Automatic within a roster"
        }
    }

    var detail: LocalizedStringKey {
        switch self {
        case .guild: "Any eligible writer in this Guild. No peer Guilds."
        case .named: "One member must be chosen. No fallback if unavailable."
        case .automatic: "Only explicitly listed members may write. No open distribution."
        }
    }
}

struct NewRollout: View {
    let session: DesktopSession
    @State private var editing = false
    @State private var catalog: RolloutCatalog?
    @State private var unavailable = false

    init(session: DesktopSession) {
        self.session = session
        _editing = State(initialValue: !session.guild.currentWriters().isEmpty)
    }

    var body: some View {
        Panel {
            HStack {
                Label("Answer generation", systemImage: "flask").font(.headline)
                Spacer()
                Button(editing ? "Close editor" : "Create a draft") {
                    unavailable = false
                    editing.toggle()
                }.buttonStyle(.borderedProminent)
            }
            if editing {
                if let catalog {
                    RolloutEditor(session: session, catalog: catalog)
                } else if unavailable {
                    Text("These templates require a matching Rust helper.")
                } else {
                    ProgressView().controlSize(.small).task {
                        let list = try? await session.tool.rolloutCatalog()
                        guard !Task.isCancelled else { return }
                        catalog = list
                        unavailable = list == nil
                    }
                }
            }
        }
    }
}

struct RolloutEditor: View {
    let session: DesktopSession
    let catalog: RolloutCatalog
    @State private var selected = ""
    @State private var name = ""
    @State private var author = ""
    @State private var guild = ""
    @State private var license = ""
    @State private var repository = ""
    @State private var answers = ""
    @State private var tokens = ""
    @State private var size = ""
    @State private var mode: Rollout.Mode?
    @State private var review: RolloutReview?
    @State private var checking = false
    @State private var refused = false

    init(session: DesktopSession, catalog: RolloutCatalog, initial: Rollout? = nil) {
        self.session = session
        self.catalog = catalog
        let first = catalog.models[0]
        _selected = State(initialValue: initial?.model ?? first.id)
        _name = State(initialValue: initial?.name ?? "")
        _author = State(initialValue: initial?.author ?? "")
        _guild = State(initialValue: initial?.guild ?? "")
        _license = State(initialValue: initial?.license ?? "")
        _repository = State(initialValue: initial?.publish_target ?? "")
        _answers = State(initialValue: String(initial?.rollouts_per_prompt ?? first.rollouts_per_prompt))
        _tokens = State(initialValue: String(initial?.max_tokens ?? first.max_tokens))
        _size = State(initialValue: String(initial?.shard_size ?? first.shard_size))
        _mode = State(initialValue: initial?.mode)
    }

    private var model: RolloutCatalog.Model {
        catalog.models.first { $0.id == selected } ?? catalog.models[0]
    }

    private var request: Rollout? {
        guard let mode, !name.isEmpty, !author.isEmpty, !guild.isEmpty, !repository.isEmpty,
              !license.isEmpty, let samples = UInt32(answers), (1...256).contains(samples),
              let maxTokens = UInt32(tokens), (1...32768).contains(maxTokens),
              let shard = UInt32(size), shard > 0 else { return nil }
        return Rollout(name: name, author: author, guild: guild, license: license, publish_target: repository,
                       model: selected, dataset: model.dataset, rollouts_per_prompt: samples,
                       max_tokens: maxTokens, shard_size: shard, mode: mode)
    }

    var body: some View {
        Group {
            HStack {
                Picker("Model", selection: $selected) {
                    ForEach(catalog.models) { item in
                        Text(verbatim: item.model_uri.replacingOccurrences(of: "hf://Qwen/", with: "")).tag(item.id)
                    }
                }
                Text("Minimum \(model.min_vram_gb) GB").foregroundStyle(.secondary)
            }.onChange(of: selected) {
                answers = String(model.rollouts_per_prompt)
                tokens = String(model.max_tokens)
                size = String(model.shard_size)
            }
            DisclosureGroup("GSM-Hard · \(model.dataset_items) questions · fixed inputs") {
                VStack(alignment: .leading, spacing: 6) {
                    Text(verbatim: model.model_uri + "@" + model.model_revision)
                    Text(verbatim: model.dataset_uri)
                    Text(verbatim: "SHA-256 " + model.dataset_sha256)
                    ForEach(model.runtimes, id: \.self) { Text(verbatim: $0) }
                }.font(.caption.monospaced()).textSelection(.enabled).padding(.top, 8)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            HStack(spacing: 16) {
                number("Answers per question", "1–256", $answers)
                number("Token limit", "1–32768", $tokens)
                number("Questions per shard", "1+", $size)
            }
            Divider()
            field("Experiment name", "Name", $name)
            field("Author", "github:…", $author)
            field("Home Guild", "lab.example", $guild)
            field("Public output", "hf://datasets/…", $repository)
            Picker("Open license", selection: $license) {
                Text("Choose a license").tag("")
                ForEach(catalog.licenses, id: \.self) { Text(verbatim: $0).tag($0) }
            }
            Text("Publish the verified output within \(model.publication_deadline_hours) hours of closure.")
                .foregroundStyle(.secondary)
            Divider()
            Picker("Writers", selection: $mode) {
                Text("Select a scope").tag(nil as Rollout.Mode?)
                ForEach(Rollout.Mode.allCases, id: \.self) { choice in
                    Text(choice.title).tag(Optional(choice))
                }
            }
            if let mode { Text(mode.detail).foregroundStyle(.secondary) }
            if mode == .guild && (session.guild.roster.lost || !session.guild.roster.entries.isEmpty) {
                Label("Clear your selected members before choosing the whole Guild.", systemImage: "exclamationmark.triangle")
                Button("Clear selection") { session.guild.clearWriters() }
            }
        }
        .textFieldStyle(.roundedBorder)
        .disabled(checking)

        HStack {
            Text("Local review only. No submission.").foregroundStyle(.secondary)
            Spacer()
            if checking { ProgressView().controlSize(.small) }
            Button("Review estimate") { estimate() }
                .buttonStyle(.borderedProminent)
                .disabled(checking || request == nil || (mode == .guild && (session.guild.roster.lost || !session.guild.roster.entries.isEmpty)))
        }
        .onChange(of: request) { review = nil; refused = false }
        if refused {
            Label("Check your name, handle, Guild, publication target and limits.", systemImage: "exclamationmark.triangle")
        }
        if let review, review.request == request {
            RolloutSummary(session: session, review: review).id(review.file.digest)
        }
    }

    private func field(_ title: LocalizedStringKey, _ hint: LocalizedStringKey, _ value: Binding<String>) -> some View {
        HStack {
            Text(title).frame(width: 138, alignment: .leading)
            TextField(hint, text: value).accessibilityLabel(title)
        }
    }

    private func number(_ title: LocalizedStringKey, _ hint: LocalizedStringKey, _ value: Binding<String>) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(title).font(.callout)
            TextField(hint, text: value).accessibilityLabel(title)
        }
    }

    private func estimate() {
        guard let input = request else { return }
        review = nil
        refused = false
        checking = true
        Task {
            let result = try? await session.tool.rollout(input, catalog: catalog)
            checking = false
            guard input == request else { return }
            review = result
            refused = result == nil
        }
    }
}
