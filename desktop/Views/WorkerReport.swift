import SwiftUI

extension Diagnosis.Check {
    var guidance: LocalizedStringKey {
        switch next_action {
        case "verify_membership": "Verify your Guild membership."
        case "verify_display_grant": "Check the read-only display permission."
        case "configure_member_identity": "Configure the member identity and broker."
        case "review_service_plan": "Review service settings before starting."
        case "configure_guild_domain": "Configure the Guild domain."
        case "review_controller_restart": "Review the controller restart."
        case "monitor_controller": "Monitor the controller."
        default: "Check the local service."
        }
    }
}

func localPhase(_ phase: String) -> LocalizedStringKey {
    switch phase {
    case "starting": "Starting"
    case "running": "Running"
    case "stopping": "Stopping"
    case "stopped": "Stopped"
    case "stale": "Stale"
    case "failed": "Failed"
    case "queued": "Queued"
    case "passed": "Passed"
    case "cancelled": "Cancelled"
    default: "Unknown"
    }
}

private func reason(_ code: String) -> LocalizedStringKey {
    switch code {
    case "zero_daily_allowance": "The daily allowance is zero."
    case "device_not_enrolled": "This worker hasn’t been paired."
    case "reservation_unverified": "Exclusive access to this GPU is unverified."
    case "multiple_slots_unsupported": "This worker supports one slot."
    case "unsupported_runtime": "A runtime is unavailable on this Mac."
    case "execution_unsupported": "Registration permits control only."
    case "target_changed": "The broker address or key has changed."
    case "revoked": "Device revoked."
    case "proof_expired": "Device proof expired."
    case "confirmation_pending": "Waiting for device confirmation."
    case "emergency_locked": "Emergency lock is active."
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
                LabeledContent("Supervisor") { Text(localPhase(local.supervisor)) }
                if let phase = local.check?.phase {
                    LabeledContent("Last supervised check") { Text(localPhase(phase)) }
                }
            }
        }
    }
}
