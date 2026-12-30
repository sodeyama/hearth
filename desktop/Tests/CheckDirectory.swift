import Foundation

@MainActor
func checkAuthorizedRead(_ tool: Tool, _ state: String) async throws {
    let profile = try Profile("lab")
    let session = DesktopSession(tool: tool, profile: profile)
    await session.start()
    let guild = session.guild
    guard let endpoint = guild.destination, !guild.connected, guild.view == nil,
          endpoint.privateControl, endpoint.address.hasPrefix("http://127.0.0.1:") else {
        preconditionFailure("Unexpected private test profile")
    }
    guild.connect(endpoint, tool: tool, seconds: 30)
    let deadline = ContinuousClock.now + .seconds(12)
    while guild.view == nil, ContinuousClock.now < deadline, guild.connected {
        try await Task.sleep(for: .milliseconds(40))
    }
    guard let result = guild.view, result.credit != nil, result.jobs != nil, result.directory != nil,
          let inventory = result.inventory, inventory.scope == "control-only" else {
        preconditionFailure("A member operation was unavailable")
    }
    switch state {
    case "owner":
        precondition(result.offers().isEmpty && inventory.devices.count == 2)
    case "free", "busy":
        guard let slot = result.offers().first, result.offers().count == 1 else {
            preconditionFailure("Expected one visible advertisement")
        }
        precondition(slot.disclosure.free == (state == "free") && slot.disclosure.memory_gib == 4)
        precondition(inventory.devices.isEmpty)
        guild.select(slot.id)
        precondition(guild.selection == slot.id)
    case "empty":
        precondition(result.offers().isEmpty && inventory.devices.isEmpty)
    default: preconditionFailure("Unknown scenario")
    }
    session.invalidate()
    precondition(guild.view == nil && guild.selection == nil && !guild.connected)
    print("Desktop verified", state)
}
