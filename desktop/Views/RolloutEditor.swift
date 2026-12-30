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
    @State private var unavailable = false

    init(session: DesktopSession) {
        self.session = session
        _editing = State(initialValue: session.rolloutForm != nil || !session.guild.currentWriters().isEmpty)
    }

    var body: some View {
        Panel {
            HStack {
                Label("Answer generation", systemImage: "flask").font(.headline)
                Spacer()
                Button(editing ? "Discard fields" : "Create a draft") {
                    unavailable = false
                    if editing { session.rolloutForm = nil }
                    editing.toggle()
                }.buttonStyle(.borderedProminent)
            }
            if editing {
                if let form = session.rolloutForm {
                    RolloutEditor(session: session, form: form)
                } else if unavailable {
                    Text("These templates require a matching Rust helper.")
                } else {
                    ProgressView().controlSize(.small).task {
                        let list = try? await session.tool.rolloutCatalog()
                        guard !Task.isCancelled else { return }
                        if let list { session.rolloutForm = RolloutForm(catalog: list) }
                        unavailable = list == nil
                    }
                }
            }
        }
    }
}

struct RolloutEditor: View {
    let session: DesktopSession
    @Bindable var form: RolloutForm
    @State private var review: RolloutReview?
    @State private var checking = false
    @State private var refused = false
    private var model: RolloutCatalog.Model { form.model }
    private var mode: Rollout.Mode? { form.mode }
    private var request: Rollout? { form.request }

    var body: some View {
        Group {
            HStack {
                Picker("Model", selection: $form.selected) {
                    ForEach(form.catalog.models) { item in
                        Text(verbatim: item.model_uri.replacingOccurrences(of: "hf://Qwen/", with: "")).tag(item.id)
                    }
                }
                Text("Minimum \(model.min_vram_gb) GB").foregroundStyle(.secondary)
            }.onChange(of: form.selected) {
                form.answers = String(model.rollouts_per_prompt)
                form.tokens = String(model.max_tokens)
                form.size = String(model.shard_size)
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
                number("Answers per question", "1–256", $form.answers)
                number("Token limit", "1–32768", $form.tokens)
                number("Questions per shard", "1+", $form.size)
            }
            Divider()
            field("Experiment name", "Name", $form.name)
            field("Author", "github:…", $form.author)
            field("Home Guild", "lab.example", $form.guild)
            field("Public output", "hf://datasets/…", $form.repository)
            Picker("Open license", selection: $form.license) {
                Text("Choose a license").tag("")
                ForEach(form.catalog.licenses, id: \.self) { Text(verbatim: $0).tag($0) }
            }
            Text("Publish the verified output within \(model.publication_deadline_hours) hours of closure.")
                .foregroundStyle(.secondary)
            Divider()
            Picker("Writers", selection: $form.mode) {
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
            let result = try? await session.tool.rollout(input, catalog: form.catalog)
            checking = false
            guard input == request else { return }
            review = result
            refused = result == nil
        }
    }
}
