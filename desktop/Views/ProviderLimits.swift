import SwiftUI

struct ProviderLimits: View {
    let tool: Tool
    @State private var plan: ProviderScenario
    @State private var review: ProviderReview?
    @State private var showHistory: Bool
    @State private var working = false
    @State private var failed = false
    @State private var generation = UUID()
    @State private var pending: Task<Void, Never>?

    init(tool: Tool, plan: ProviderScenario = ProviderScenario(), review: ProviderReview? = nil, history: Bool = false) {
        self.tool = tool
        _plan = State(initialValue: plan)
        _review = State(initialValue: review)
        _showHistory = State(initialValue: history)
    }

    var body: some View {
        Panel {
            Label("Try provider limits", systemImage: "slider.horizontal.3").font(.title2.bold())
            Text("Test a proposal for generation across two Guilds. Enter example values. No account is read or changed.")
                .fixedSize(horizontal: false, vertical: true)
            Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 10) {
                GridRow {
                    Text("Providing Guild")
                    TextField("west.example", text: $plan.provider)
                }
                GridRow {
                    Text("Requesting member")
                    TextField("github:name@east.example", text: $plan.requester)
                }
                GridRow {
                    Text("Writer price per shard")
                    HStack {
                        TextField("NCU", text: $plan.price)
                        Text("NCU")
                        Stepper("Try \(plan.attempts) shards", value: $plan.attempts, in: 1...32)
                    }
                }
            }.textFieldStyle(.roundedBorder).autocorrectionDisabled()
            Toggle("Assume the owner allows this member to request generation", isOn: $plan.owner)
            Toggle("Assume the provider allows this member’s Guild", isOn: $plan.operatorRule)
            if plan.operatorRule {
                HStack {
                    Text("Exposure limit")
                    TextField("Leave blank to block all", text: $plan.exposure)
                        .textFieldStyle(.roundedBorder)
                    Text("NCU")
                    Stepper("Up to \(plan.maxOpen) open", value: $plan.maxOpen, in: 1...Int(UInt32.max))
                }
                Text("Zero permits repayment only. Other jobs for the same Guild count toward both limits.")
                    .fixedSize(horizontal: false, vertical: true)
            }
            DisclosureGroup(isExpanded: $showHistory) {
                ProviderHistory(plan: $plan).padding(.vertical, 8)
            } label: {
                if plan.held.isEmpty && plan.delivered == "0" && plan.owed == "0" && plan.writtenOff == "0" {
                    Text("Start with an empty ledger")
                } else {
                    Text("Earlier amounts and holds (\(plan.held.count))")
                }
            }
            HStack {
                Button("Check limits") { calculate() }.buttonStyle(.borderedProminent)
                    .disabled(working || (try? plan.payload()) == nil)
                Button("Clear fields") { clear(); plan = ProviderScenario() }
                if working { ProgressView().controlSize(.small) }
            }
            if !plan.price.isEmpty && (try? plan.payload()) == nil {
                Text("Check both Guilds, the member ID and positive price. Use a decimal point and up to 15 characters per amount.")
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let review, review.matches(plan) {
                Divider()
                Text("\(review.fit) of \(review.attempts) fit").font(.title3.bold()).monospacedDigit()
                Text(review.reason.title).fixedSize(horizontal: false, vertical: true)
                Text("No slots or NCU reserved. Device availability and audit staffing are separate checks.")
                    .fixedSize(horizontal: false, vertical: true).foregroundStyle(.primary.opacity(0.8))
            } else if failed {
                Label("Check the example amounts and limits.", systemImage: "exclamationmark.triangle")
            }
        }
        .onChange(of: plan) { clear() }
        .onDisappear { clear(); plan = ProviderScenario() }
    }

    private func clear() {
        generation = UUID()
        pending?.cancel()
        pending = nil
        working = false
        failed = false
        review = nil
    }

    private func calculate() {
        clear()
        let token = generation
        let input = plan
        working = true
        pending = Task {
            let reply = try? await tool.reviewProvider(input)
            guard !Task.isCancelled, token == generation, plan == input else { return }
            review = reply
            failed = reply == nil
            working = false
            pending = nil
        }
    }
}

private extension ProviderReview.Reason {
    var title: LocalizedStringKey {
        switch self {
        case .missingOwner, .ownerScope: "The owner must include this member and kind of work."
        case .missingOperator, .operatorScope: "The operator must allow this Guild and kind of work."
        case .creditUnset: "No credit limit was set. Even repayment is blocked."
        case .concurrent: "The open commitment limit blocks the next shard."
        case .exposure: "The next quote exceeds the available credit or cannot be counted exactly."
        case .allFit: "All proposed quotes fit. Further requests were not checked."
        case .unsupported: "This trial supports generation only."
        }
    }
}

private struct ProviderHistory: View {
    @Binding var plan: ProviderScenario

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Use settled deliveries only. Enter holds separately in order with their original limits.")
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                amount("Delivered NCU", $plan.delivered)
                amount("We owe NCU", $plan.owed)
                amount("Written off NCU", $plan.writtenOff)
            }
            ForEach($plan.held) { $row in
                HStack {
                    amount("Quote NCU", $row.price)
                    amount("Prior limit NCU", $row.exposure)
                    Stepper("Up to \(row.maxOpen) open", value: $row.maxOpen, in: 1...Int(UInt32.max))
                    Button {
                        let id = row.id
                        plan.held.removeAll { $0.id == id }
                    } label: {
                        Label("Remove hold", systemImage: "minus.circle")
                    }.labelStyle(.iconOnly)
                }
            }
            Button("Add a held quote") { plan.held.append(.init()) }
        }.textFieldStyle(.roundedBorder)
    }

    private func amount(_ title: LocalizedStringKey, _ value: Binding<String>) -> some View {
        VStack(alignment: .leading) {
            Text(title).font(.caption.bold())
            TextField(title, text: value).labelsHidden()
        }
    }
}
