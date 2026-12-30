import Foundation

@MainActor
func checkPreparation(_ tool: Tool) async throws {
    let profile = try Profile("three-roles")
    await expect(.invalid) { _ = try await tool.prepare(profile, roles: []) }
    let first = try await tool.prepare(profile, roles: Set(Role.allCases))
    let second = try await tool.prepare(profile, roles: [.console])
    precondition(first.id != second.id)
    await expect(.refused) { _ = try await tool.inspect(profile) }
    try await expectWrongProfile(tool, plan: first)
    let saved = try await tool.save(first, for: profile)
    precondition(saved.intake == "off" && saved.roles == Set(Role.allCases) && saved.revision == 1)
    await expect(.refused) { _ = try await tool.prepare(profile, roles: [.controller]) }
    await expect(.refused) { _ = try await tool.save(second, for: profile) }
    let confirmed = try await tool.inspect(profile)
    precondition(confirmed.revision == 1 && confirmed.roles == saved.roles)
}

@MainActor
private func expectWrongProfile(_ tool: Tool, plan: Preview) async throws {
    let other = try Profile("unrelated")
    await expect(.superseded) { _ = try await tool.save(plan, for: other) }
    await expect(.refused) { _ = try await tool.inspect(other) }
}

@MainActor
func checkPreview(_ tool: Tool) async throws {
    let create = try Profile("new-worker")
    let other = try Profile("new-display")
    let session = DesktopSession(tool: tool, profile: create)
    await session.start()
    await session.prepare([.worker])
    precondition(session.preview?.intent.roles == [.worker])
    await session.select(other)
    precondition(session.preview == nil)
    await session.prepare([.console])
    let cancelled = session.preview!
    session.discard()
    await session.save(cancelled)
    await expect(.refused) { _ = try await tool.inspect(other) }
    await session.prepare([.console])
    let accepted = session.preview!
    await session.save(accepted)
    await session.save(accepted)
    precondition(session.change == .saved(1) && session.diagnosis?.roles == [.console])
    precondition(!session.canStop && session.preview == nil)
    await session.select(create)
    await session.prepare([.worker])
    session.ask(.now)
    precondition(session.preview == nil)
    await expect(.refused) { _ = try await tool.inspect(create) }
}
