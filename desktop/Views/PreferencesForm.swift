import SwiftUI

extension Preference {
    var title: LocalizedStringKey {
        switch self {
        case .ac: "On external power only"
        case .idle: "Only while away"
        case .load: "Host load threshold (%)"
        case .daily: "Minutes per day"
        case .budget: "Memory budget (MiB)"
        case .thermal: "Stop at heat level"
        case .slots: "Simultaneous tasks"
        case .schedule: "Hours"
        }
    }
}

extension PreferenceValue {
    var display: String {
        switch self {
        case .count(let n): String(n)
        case .flag(let b): b ? String(localized: "Yes") : String(localized: "No")
        case .level(let level): level
        case .windows(let rows):
            rows.isEmpty ? String(localized: "No hours") : rows.map { w in
                let days = w.days.map(String.init).joined(separator: ",")
                return "\(days) · \(w.start)–\(w.end) · UTC\(w.utc_offset_minutes >= 0 ? "+" : "")\(w.utc_offset_minutes) min"
            }.joined(separator: "\n")
        }
    }
}

struct WorkerSettings: View {
    let session: DesktopSession
    let row: Diagnosis
    @State private var saved: Preferences?
    @State private var failed = false

    var body: some View {
        if let saved { HostPanel(saved: saved) }
        Panel {
            Label("Sharing preferences", systemImage: "slider.horizontal.3").font(.title2.bold())
            Text("Saved only. These settings cannot enable work or enforce hardware limits in this build.")
                .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if let saved {
                PreferenceEditor(session: session, saved: saved)
            } else if failed {
                Label("Settings unavailable. Refresh before making changes.", systemImage: "exclamationmark.triangle")
                Button("Try again") { Task { await load() } }
            } else {
                ProgressView()
            }
        }.task { await load() }
    }

    private func load() async {
        failed = false
        saved = try? await session.tool.preferences(for: row)
        failed = saved == nil
    }
}

private struct PreferenceEditor: View {
    let session: DesktopSession
    let saved: Preferences
    @State private var values: [Preference: PreferenceValue] = [:]
    @State private var active = false
    @State private var window = TimeWindow(days: Array(1...7), start: "22:00", end: "06:00",
                                          utc_offset_minutes: TimeZone.current.secondsFromGMT() / 60)
    @State private var hours: [TimeWindow] = []
    @State private var numbers: [Preference: String] = [:]

    private var edits: [Preference: PreferenceValue]? {
        var next = values
        for (key, text) in numbers {
            if text.isEmpty, saved[key] == nil { continue }
            guard let number = Int(text) else { return nil }
            next[key] = .count(number)
        }
        if hours.count <= 1 { next[.schedule] = .windows(active ? [window] : []) }
        let changed = next.filter { saved[$0.key] != $0.value }
        guard changed.allSatisfy({ (try? $0.key.assignment($0.value)) != nil }) else { return nil }
        return changed
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 18) {
                ForEach([Preference.ac, .idle], id: \.self) { key in
                    Toggle(key.title, isOn: Binding(
                        get: { (values[key] ?? saved[key]) == .flag(true) },
                        set: { values[key] = .flag($0) }
                    ))
                }
            }
            Divider()
            ForEach([Preference.daily, .budget, .load], id: \.self) { key in
                LabeledContent(key.title) {
                    TextField("Unset", text: Binding(
                        get: { numbers[key] ?? "" }, set: { numbers[key] = $0 }
                    ))
                        .multilineTextAlignment(.trailing).frame(width: 110)
                        .accessibilityLabel(key.title)
                }
            }
            LabeledContent(Preference.thermal.title) {
                Picker(Preference.thermal.title, selection: Binding(
                    get: { (values[.thermal] ?? saved[.thermal])?.display ?? "serious" },
                    set: { values[.thermal] = .level($0) }
                )) {
                    Text("Fair").tag("fair")
                    Text("Serious").tag("serious")
                }.labelsHidden().pickerStyle(.segmented).frame(width: 190)
            }
            LabeledContent(Preference.slots.title) {
                if saved[.slots] == .count(1) || values[.slots] == .count(1) {
                    Text("1 task")
                } else {
                    Button("Restrict to one") { values[.slots] = .count(1) }
                }
            }
            Divider()
            if hours.count > 1 {
                Text("Multiple windows are preserved. Edit them with the CLI.")
                Text(verbatim: PreferenceValue.windows(hours).display).font(.callout.monospaced())
            } else {
                schedule
            }
            Divider()
            HStack {
                if edits == nil {
                    Text("Check times, days and limits.").foregroundStyle(.orange)
                } else {
                    Text("Zero minutes or an empty schedule blocks every hour.")
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Review changes") {
                    guard let edits else { return }
                    Task { await session.revise(saved, edits: edits) }
                }.buttonStyle(.borderedProminent).disabled(edits?.isEmpty != false)
            }
        }
        .disabled(session.preparing || session.saving || session.proposed != nil)
        .onAppear {
            guard numbers.isEmpty else { return }
            for key in [Preference.daily, .budget, .load] { numbers[key] = saved[key]?.display ?? "" }
            if case .windows(let entries) = saved[.schedule] {
                hours = entries
                active = !entries.isEmpty
                if let first = entries.first { window = first }
            }
        }
    }

    @ViewBuilder
    private var schedule: some View {
        Toggle("Allow a time window", isOn: $active)
        if active {
            HStack {
                ForEach(1...7, id: \.self) { day in
                    let label = Calendar.current.shortStandaloneWeekdaySymbols[day % 7]
                    Toggle(label, isOn: Binding(get: { window.days.contains(day) }, set: { enabled in
                        window.days.removeAll { $0 == day }
                        if enabled { window.days.append(day); window.days.sort() }
                    })).toggleStyle(.button)
                }
            }
            HStack {
                Text("From")
                TextField("HH:MM", text: $window.start).frame(width: 65).accessibilityLabel("Start")
                Text("to")
                TextField("HH:MM", text: $window.end).frame(width: 65).accessibilityLabel("End")
                Spacer()
                Text("UTC offset (min)")
                TextField("Offset", value: $window.utc_offset_minutes, format: .number.grouping(.never))
                    .frame(width: 70)
            }
            Text("The offset is fixed. A window ending earlier continues past midnight.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }
}
