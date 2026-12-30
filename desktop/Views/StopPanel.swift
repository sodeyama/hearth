import SwiftUI

extension DesktopSession {
    var intakeTitle: LocalizedStringKey {
        if locked { return "Emergency lock" }
        if sharing?.intake == "off" { return "Sharing off" }
        if diagnosis != nil && diagnosis?.worker == nil { return "No worker role" }
        return "Sharing unknown"
    }

    var stopTitle: LocalizedStringKey {
        if unresolved != nil { return "Stop unconfirmed. Check again or repeat the same request." }
        if diagnosis != nil && diagnosis?.worker == nil { return "No worker is configured for this profile." }
        if ready && sharing == nil { return "The worker status could not be read. You can still request a stop." }
        guard let decision = sharing?.stop else { return "No confirmed stop on record." }
        if decision.exited { return "Supervisor confirmed process exit." }
        if decision.state == "pending_exit" { return "Waiting for the current process to exit." }
        if decision.state == "intake_closed" { return "Intake closed. No process exit established." }
        return "Process exit unconfirmed."
    }
}

struct StopPanel: View {
    let session: DesktopSession

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label(session.intakeTitle, systemImage: session.locked ? "lock.shield" : "pause.circle")
                .font(.headline)
            if session.ready && (session.unresolved != nil || session.observedAt != nil) {
                Text(session.stopTitle).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if let request = session.proposed {
                Text(request.mode == .now
                     ? "Lock this worker and interrupt its supervised process?"
                     : "Close intake and let the current process finish?").bold()
                    .fixedSize(horizontal: false, vertical: true)
                Text(verbatim: request.profile.name).font(.body.monospaced())
                HStack {
                    Button("Cancel") { session.cancelStop() }
                    Button("Confirm stop", role: .destructive) {
                        Task { await session.confirm(request) }
                    }.disabled(!session.canStop)
                }
            } else if session.canStop {
                HStack {
                    Button("Finish current") { session.ask(.finish) }
                        .disabled(session.locked || session.unresolved?.mode == .now)
                    Button("Stop now", role: .destructive) { session.ask(.now) }
                }.disabled(session.sending != nil)
            }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct StatusMenu: View {
    let session: DesktopSession
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label("Hearth", systemImage: "flame.fill").font(.title3.bold())
                Spacer()
                Button { Task { await session.refresh() } } label: {
                    Label("Refresh", systemImage: "arrow.clockwise")
                }.labelStyle(.iconOnly)
            }
            Text(verbatim: session.profile.name).font(.body.monospaced())
            if let observed = session.observedAt {
                Text("Local check at \(observed, style: .time)").font(.caption).foregroundStyle(.secondary)
            }
            StopPanel(session: session)
            if session.diagnosis?.worker != nil {
                Text("Managed intake is disabled.").font(.caption)
                if let phase = session.sharing?.check?.phase {
                    LabeledContent("Last supervised check") { Text(localPhase(phase)) }.font(.caption)
                }
            }
            Divider()
            Text("Quitting leaves services running.").font(.caption).foregroundStyle(.secondary)
            HStack {
                Button("Show dashboard") {
                    openWindow(id: "dashboard")
                    NSApp.activate(ignoringOtherApps: true)
                }
                Spacer()
                Button("Quit") { NSApp.terminate(nil) }
            }
        }.padding(18).frame(width: 324)
    }
}
