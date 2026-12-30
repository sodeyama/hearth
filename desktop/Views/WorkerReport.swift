import SwiftUI

private func reason(_ code: String) -> LocalizedStringKey {
    switch code {
    case "zero_daily_allowance": "The daily allowance is zero."
    case "device_not_enrolled": "This worker hasn’t been paired."
    case "reservation_unverified": "Exclusive access to this GPU is unverified."
    case "multiple_slots_unsupported": "This worker supports one slot."
    case "unsupported_runtime": "A runtime is unavailable on this Mac."
    case "execution_unsupported": "Registration permits control only."
    case "sharing_off": "Managed intake is disabled."
    default: "Worker condition — \(code)"
    }
}

struct WorkerReport: View {
    let worker: Diagnosis.Check
    let sharing: Sharing?

    var body: some View {
        Panel {
            Label("What prevents new work?", systemImage: "pause.circle").font(.headline)
            ForEach(worker.blocked_by ?? [], id: \.self) { code in
                Label(reason(code), systemImage: "minus.circle")
            }
            if worker.managed_execution?.shutdown_bound_ms == nil {
                Label("The host has no verified shutdown bound.", systemImage: "minus.circle")
            }
            if worker.managed_execution?.wake_fence != "verified" {
                Label("Safe recovery after sleep is unverified.", systemImage: "minus.circle")
            }
            if !worker.missing.isEmpty {
                Divider()
                Text("Missing worker settings").font(.headline)
                Text(verbatim: worker.missing.joined(separator: "  ")).font(.callout.monospaced())
                    .textSelection(.enabled).foregroundStyle(.secondary)
            }
            if let local = sharing {
                Divider()
                LabeledContent("Supervisor") { Text(verbatim: local.supervisor) }
                if let phase = local.check?.phase {
                    LabeledContent("Last supervised check") { Text(verbatim: phase) }
                }
            }
        }
    }
}
