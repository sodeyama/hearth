import Foundation

@MainActor
func checkMemberDraft(_ session: DesktopSession, slot: Advertisement) async throws {
    let guild = session.guild
    let tool = session.tool
    let catalog = try await tool.rolloutCatalog()
    let named = try await tool.rollout(sampleRollout(.named), catalog: catalog)
    await expect(.unavailable) { _ = try await guild.memberDraft(named, tool: tool) }
    guild.choose(slot)
    precondition(guild.currentWriters() == [slot])
    let local = try await tool.rollout(sampleRollout(.guild), catalog: catalog)
    await expect(.unavailable) { _ = try await guild.memberDraft(local, tool: tool) }
    var other = sampleRollout(.automatic)
    other.author = "github:someone"
    let mismatch = try await tool.rollout(other, catalog: catalog)
    await expect(.unavailable) { _ = try await guild.memberDraft(mismatch, tool: tool) }

    for mode in [Rollout.Mode.named, .automatic] {
        let template = try await tool.rollout(sampleRollout(mode), catalog: catalog)
        let draft = try await guild.memberDraft(template, tool: tool)
        precondition(draft.current(in: guild, template: template))
        precondition(!draft.current(in: guild, template: local))
        let receipt = draft.receipt
        let member = "github:bob@home.example"
        precondition(receipt.checked(template: template, pins: [slot.owner], member: member))
        let wrong = Advertisement.Owner(member: slot.owner.member, key: "changed", guild: slot.owner.guild)
        precondition(!receipt.checked(template: template, pins: [wrong], member: member))
        precondition(!receipt.checked(template: named, pins: [], member: member))
        precondition(receipt.draft.assignment.mode == mode)
        let contents = String(decoding: draft.file.data, as: UTF8.self)
        precondition(contents.contains(slot.owner.member) && contents.contains(slot.owner.key))
        precondition(!contents.contains(slot.slot) && !contents.contains(slot.disclosure.label))
        guild.clearWriters()
        precondition(!draft.current(in: guild, template: template))
        guild.choose(slot)
        precondition(!draft.current(in: guild, template: template))
    }
    guild.clearWriters()
    precondition(guild.draftTask == nil)
}
