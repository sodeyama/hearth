import Foundation

@MainActor
func checkMembershipSession(_ tool: Tool) async throws {
    let session = MembershipSession()
    let input = try await sampleMemberInput(tool)
    let output = input.identity!.deletingLastPathComponent().appending(path: "session.json")
    precondition(!session.ready && !session.canSign)
    session.input = input
    precondition(session.ready)
    session.check(tool)
    let stale = session.pending
    session.input.partners[0].guild.domain = "elsewhere.example"
    await stale?.value
    precondition(session.review == nil && session.problem == nil && !session.canSign)
    session.input = input
    session.check(tool)
    await session.pending?.value
    let first = session.review!
    precondition(!session.canSign)
    session.confirmation = first.reference
    precondition(!session.canSign)
    session.acknowledged = true
    precondition(session.canSign)
    session.tick(first.observed.addingTimeInterval(10))
    session.tick(first.observed.addingTimeInterval(9))
    precondition(session.problem == .expired && session.review == nil)
    precondition(!session.canSign && !session.acknowledged && session.confirmation.isEmpty)
    session.check(tool)
    await session.pending?.value
    session.confirmation = first.reference
    session.acknowledged = true
    precondition(!session.canSign)
    session.confirmation = session.review!.reference
    session.save(tool, reference: first.reference, destination: output)
    precondition(session.pending == nil && !FileManager.default.fileExists(atPath: output.path))
    session.save(tool, reference: session.confirmation, destination: output)
    precondition(!session.canSign && !session.acknowledged && session.review == nil)
    await session.pending?.value
    precondition(session.saved && session.problem == nil && FileManager.default.fileExists(atPath: output.path))
    session.step = .verify
    precondition(!session.ready && !session.saved)
    session.application = output
    session.decision = output
    precondition(!session.ready)
    session.decision = output.deletingLastPathComponent().appending(path: "missing.json")
    precondition(session.ready)
    session.check(tool)
    await session.pending?.value
    precondition(session.outcome == nil && session.problem == .invalid)
    session.clear()
    precondition(!session.ready && session.input.identity == nil && session.problem == nil)
}
