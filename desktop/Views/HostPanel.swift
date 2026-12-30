import SwiftUI

@MainActor
@Observable
private final class LocalMonitor {
    var current: Sample?
    var hardware: HostReadings?
    private var pressure: Pressure?
    private var source: DispatchSourceMemoryPressure?
    private var previous: CPUCounter?

    func reset() {
        previous = nil
        current = nil
        pressure = nil
    }

    func run() async {
        let reader = HostReadings()
        hardware = reader
        let events = DispatchSource.makeMemoryPressureSource(eventMask: [.normal, .warning, .critical],
                                                            queue: .main)
        events.setEventHandler { [weak self] in
            MainActor.assumeIsolated {
                guard let self, let flags = self.source?.data else { return }
                if flags.contains(.critical) { self.pressure = .critical }
                else if flags.contains(.warning) { self.pressure = .warning }
                else if flags.contains(.normal) { self.pressure = .normal }
            }
        }
        source = events
        events.activate()
        defer { events.cancel() }
        while !Task.isCancelled {
            let now = CPUCounter.read()
            let percent = previous.flatMap { now?.percent(since: $0) }
            previous = now
            current = reader.sample(cpu: percent, pressure: pressure)
            do { try await Task.sleep(for: .seconds(2)) } catch { break }
        }
    }
}

private extension Heat {
    var label: LocalizedStringKey {
        switch self {
        case .nominal: "Normal"
        case .fair: "Fair"
        case .serious: "Serious"
        case .critical: "Critical"
        }
    }
}

private extension Sample.Issue {
    var title: LocalizedStringKey {
        switch self {
        case .schedule: "Outside the saved hours"
        case .power: "External power required"
        case .thermal: "Heat threshold reached"
        case .cpu: "CPU threshold reached"
        case .allowance: "Daily allowance is zero"
        case .memory: "Memory under pressure"
        case .awayPolicy: "Time away has no enforced threshold yet"
        case .usage: "No verified daily usage counter"
        case .pressureUnknown: "No memory pressure event observed"
        case .noSignal(let key): "Unknown signal for \(key.rawValue)"
        }
    }
}

struct HostPanel: View {
    let saved: Preferences
    @State private var monitor = LocalMonitor()

    var body: some View {
        Panel {
            HStack {
                Label("This Mac now", systemImage: "waveform.path.ecg").font(.title2.bold())
                Spacer()
                Label("Local only", systemImage: "lock").foregroundStyle(.secondary)
            }
            if let reading = monitor.current, let host = monitor.hardware {
                Grid(alignment: .leading, horizontalSpacing: 34, verticalSpacing: 16) {
                    GridRow {
                        metric("Power", reading.power.map { $0 ? "External" : "Battery or UPS" } ?? "Unknown")
                        metric("Heat", reading.heat?.label ?? "Unknown")
                        metric("CPU load", reading.cpu.map { "\($0)%" } ?? "Sampling…")
                    }
                    GridRow {
                        metric("Memory", "\(Int(host.memory >> 30)) GiB")
                        metric("Metal recommendation", host.recommended.map { "\($0 >> 20) MiB" } ?? "Unknown")
                        metric("Since input", reading.idleSeconds.map { "\($0) s" } ?? "Unknown")
                    }
                }
                Divider()
                Text("Conditions compared with saved preferences").font(.headline)
                ForEach(Array(reading.issues(saved).enumerated()), id: \.offset) { _, issue in
                    Label(issue.title, systemImage: "minus.circle").foregroundStyle(.secondary)
                }
                Text("These observations cannot open intake. The Metal figure is a recommendation for total working memory.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .task { await monitor.run() }
        .onReceive(NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.didWakeNotification)) { _ in
            monitor.reset()
        }
    }

    private func metric(_ title: LocalizedStringKey, _ value: LocalizedStringKey) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(title).foregroundStyle(.secondary)
            Text(value).font(.system(size: 19, weight: .semibold)).monospacedDigit()
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}
