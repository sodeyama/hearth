import Foundation

@MainActor
func membershipTrial(_ tool: Tool, stage: String) async throws {
    let root = tool.home
    let session = MembershipSession()
    let pin = try String(contentsOf: root.appending(path: "operator.pub"), encoding: .utf8)
    session.input = MemberInput(identity: root.appending(path: "identity.key"),
                                home: .init(domain: "home.example", key: pin), confirmedEmpty: true)
    let request = root.appending(path: "hearth-application.json")
    if stage == "apply" {
        session.check(tool)
        await session.pending?.value
        let reference = session.review!.reference
        precondition(!session.canSign && session.review!.application.audience.isEmpty)
        session.acknowledged = true
        session.confirmation = reference
        session.save(tool, reference: reference, destination: request)
        await session.pending?.value
        precondition(session.saved && !session.canSign)
        try reference.write(to: root.appending(path: "reference"), atomically: false, encoding: .utf8)
        return
    }
    let expected = try String(contentsOf: root.appending(path: "reference"), encoding: .utf8)
    session.step = .verify
    session.application = request
    if stage == "decline" {
        session.decision = root.appending(path: "other-decision.json")
        session.check(tool)
        await session.pending?.value
        precondition(session.outcome == nil && session.problem == .invalid)
    }
    session.decision = root.appending(path: "decision.json")
    session.check(tool)
    await session.pending?.value
    let reply = session.outcome!
    precondition(reply.reference == expected && reply.outcome.rawValue == stage)
    try await drawMembershipDecision(tool, session: session, stage: stage)
    session.decision = nil
    precondition(session.outcome == nil && !session.ready)
}
