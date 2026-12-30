import Foundation

@MainActor
func checkSignals(_ tool: Tool) async throws {
    let monday = ISO8601DateFormatter().date(from: "2026-01-05T13:00:00Z")!
    let night = TimeWindow(days: [1], start: "22:00", end: "06:00", utc_offset_minutes: 540)
    precondition(night.includes(monday))
    precondition(!night.includes(monday.addingTimeInterval(-1)))
    precondition(night.includes(monday.addingTimeInterval(8 * 3600 - 1)))
    precondition(!night.includes(monday.addingTimeInterval(8 * 3600)))
    precondition(!night.includes(monday.addingTimeInterval(86400)))
    let sunday = TimeWindow(days: [7], start: "23:00", end: "04:00", utc_offset_minutes: -300)
    precondition(sunday.includes(monday.addingTimeInterval(-5 * 3600)))
    precondition(!sunday.includes(monday.addingTimeInterval(-4 * 3600)))
    let time = ContinuousClock.now
    let old = CPUCounter(ticks: [1, 1, 1, 1], time: time)
    let tick = CPUCounter(ticks: [16, 26, 61, 1], time: time + .seconds(2))
    precondition(tick.percent(since: old) == 40)
    precondition(tick.percent(since: tick) == nil)
    precondition(CPUCounter(ticks: [0, 4, 4, 6], time: tick.time).percent(since: old) == nil)
    precondition(CPUCounter(ticks: tick.ticks, time: time + .seconds(50)).percent(since: old) == nil)

    let profile = try await addWorker(tool, name: "readings")
    let initial = try await tool.inspect(profile)
    let limits = try await tool.preferences(for: initial)
    let missing = Sample(date: monday, power: nil, heat: nil, idleSeconds: nil, cpu: nil, pressure: nil)
    precondition(missing.issues(limits) == [.schedule, .noSignal(.ac), .noSignal(.thermal),
                                            .noSignal(.idle), .pressureUnknown, .allowance])
    let request = try await tool.revise(limits, edits: [.schedule: .windows([night]),
        .load: .count(70), .daily: .count(90), .thermal: .level("fair")])
    let report = try await tool.save(request, for: profile)
    let configured = try await tool.preferences(for: report)
    let busy = Sample(date: monday, power: false, heat: .fair, idleSeconds: 10, cpu: 70, pressure: .warning)
    precondition(busy.issues(configured) == [.power, .thermal, .cpu, .awayPolicy, .memory, .usage])
    let quiet = Sample(date: monday, power: true, heat: .nominal, idleSeconds: 1200, cpu: 5, pressure: .normal)
    precondition(quiet.issues(configured) == [.awayPolicy, .usage])
    let status = try await tool.sharing(profile)
    precondition(status.intake == "off" && status.barrier == 0)
    let machine = HostReadings()
    precondition(machine.memory > 0)
    let actual = machine.sample(cpu: nil, pressure: nil)
    precondition(actual.pressure == nil && actual.cpu == nil)
}
