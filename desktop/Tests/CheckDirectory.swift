import Foundation

@MainActor
func checkAuthorizedRead(_ tool: Tool, _ state: String) async throws {
    let profile = try Profile("lab")
    let session = DesktopSession(tool: tool, profile: profile)
    await session.start()
    let guild = session.guild
    guard let endpoint = guild.destination, !guild.connected, guild.view == nil,
          endpoint.address.hasPrefix("http://127.0.0.1:") else {
        preconditionFailure("Unexpected private test profile")
    }
    guild.connect(endpoint, tool: tool, seconds: 30)
    let deadline = ContinuousClock.now + .seconds(12)
    while guild.view == nil, ContinuousClock.now < deadline, guild.connected {
        try await Task.sleep(for: .milliseconds(40))
    }
    if !endpoint.privateControl {
        try await checkJob(session: session, state: state)
        return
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
        try await checkMemberDraft(session, slot: slot)
    case "empty":
        precondition(result.offers().isEmpty && inventory.devices.isEmpty)
    default: preconditionFailure("Unknown scenario")
    }
    try await renderTrial(session, stage: state)
    session.invalidate()
    precondition(guild.view == nil && guild.selection == nil && !guild.connected)
    print("Desktop verified", state)
}

@MainActor
private func checkJob(session: DesktopSession, state: String) async throws {
    let guild = session.guild
    defer { guild.disconnect() }
    guard let view = guild.view, view.directory == nil, view.inventory == nil else {
        preconditionFailure("Unexpected private data")
    }
    if state == "offline" {
        precondition(view.jobs == nil && view.credit == nil && guild.readFailed)
        try await renderTrial(session, stage: state)
        print("Desktop verified", state)
        return
    }
    guard let job = view.jobs?.first, view.jobs?.count == 1, let credit = view.credit else {
        preconditionFailure("Missing member record")
    }
    precondition(job.shards.total == 4 && !credit.suspended)
    let file = session.tool.home.appending(path: "selected result.jsonl")
    switch state {
    case "submitted":
        await expect(.unavailable) { try await guild.fetch(job, into: file, tool: session.tool) }
        precondition(!FileManager.default.fileExists(atPath: file.path))
        precondition(job.state == .open && job.shards.verified == 0 && job.shards.open == 4)
        precondition(!job.artifact_ready && !job.escrow.reported && job.escrow.status == .locked)
    case "ready", "settled":
        precondition(job.state == .closed && job.shards.audited == 4 && job.shards.verified == 4)
        precondition(job.artifact_ready && job.escrow.reported == (state == "settled"))
        precondition(job.escrow.status == (state == "settled" ? .settled : .locked))
        if state == "settled" {
            precondition(credit.balance_ncu == -4 && credit.reserved_ncu == 0)
            await expect(.refused) { try await guild.fetch(job, into: file, tool: session.tool) }
        } else {
            try await guild.fetch(job, into: file, tool: session.tool)
            let data = try Data(contentsOf: file)
            precondition(data.split(separator: 10).count == 1319)
            precondition(guild.transfer == nil && guild.downloadTask == nil)
        }
    default: preconditionFailure("Unexpected job stage")
    }
    try await renderTrial(session, stage: state)
    print("Desktop verified", state)
}
