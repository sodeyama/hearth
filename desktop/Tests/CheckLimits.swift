import Foundation

@MainActor
func checkLimits(_ tool: Tool) async throws {
    let profile = try await addWorker(tool, name: "limits")
    let original = try await tool.inspect(profile)
    let prefs = try await tool.preferences(for: original)
    precondition(prefs[.daily] == .count(0) && prefs[.budget] == nil && prefs[.ac] == .flag(true))
    precondition(prefs[.schedule] == .windows([]) && prefs[.slots] == .count(1))
    let hours = TimeWindow(days: [1, 2, 3, 4, 5], start: "22:00", end: "06:00", utc_offset_minutes: 540)
    let limits: [Preference: PreferenceValue] = [
        .ac: .flag(true), .idle: .flag(false), .daily: .count(120), .budget: .count(8192),
        .thermal: .level("fair"), .slots: .count(1), .schedule: .windows([hours]), .load: .count(60),
    ]
    let plan = try await tool.revise(prefs, edits: limits)
    let before = try await tool.preferences(for: original)
    precondition(before[.daily] == .count(0))
    let changed = try await tool.save(plan, for: profile)
    precondition(changed.revision == original.revision + 1 && changed.intake == "off")
    let saved = try await tool.preferences(for: changed)
    precondition(limits.allSatisfy { saved[$0.key] == $0.value })
    await expect(.superseded) { _ = try await tool.preferences(for: original) }
    await expect(.refused) { _ = try await tool.revise(prefs, edits: [.daily: .count(0)]) }
    for invalid: [Preference: PreferenceValue] in [
        [:], [.ac: .count(1)], [.load: .count(101)], [.daily: .count(1441)],
        [.slots: .count(2)], [.schedule: .windows([hours, hours])], [.budget: .count(0)],
        [.thermal: .level("none")],
    ] {
        await expect(.invalid) { _ = try await tool.revise(saved, edits: invalid) }
    }
    let disable = try await tool.revise(saved, edits: [.schedule: .windows([]), .daily: .count(0)])
    let result = try await tool.save(disable, for: profile)
    let off = try await tool.preferences(for: result)
    precondition(off[.daily] == .count(0) && off[.budget] == .count(8192) && off[.schedule] == .windows([]))
    let session = DesktopSession(tool: tool, profile: profile)
    await session.start()
    await session.revise(saved, edits: [.budget: .count(4096)])
    precondition(session.change == .refused && session.preview == nil)
    await session.revise(off, edits: [.budget: .count(4096)])
    let review = session.preview!
    precondition(review.intent.changes.first?.before == .count(8192))
    precondition(review.intent.changes.first?.after == .count(4096))
    await session.save(review)
    precondition(session.change == .saved(result.revision + 1) && session.sharing?.intake == "off")
}
