import Foundation

@MainActor
final class TestRadio: NearbyTransport {
    var events: [@MainActor @Sendable (NearbyEvent) -> Void] = []
    var automatic: NearbyEvent?
    var failed = false
    var stops = 0

    func start(_ request: NearbyRequest, until deadline: ContinuousClock.Instant,
               emit: @escaping @MainActor @Sendable (NearbyEvent) -> Void) throws -> @MainActor () -> Void {
        if failed { throw ToolError.unavailable }
        precondition(deadline <= .now + .seconds(90) - .milliseconds(250))
        events.append(emit)
        if let automatic { emit(automatic) }
        return { [weak self] in
            self?.stops += 1
            emit(.unavailable)
        }
    }
}

@MainActor
func checkNearby(_ tool: Tool) async throws {
    checkBonjour()
    let code = "H1-012345ABCDEF"
    precondition(NearbyRequest.valid(code))
    for wrong in ["", " " + code, code.lowercased(), code + "\n", "H1-012345ABCDEG",
                  "H1-012345ＡBCDEF", "H1-012345ABCDE", "H1-012345ABCDEF0", "user@example.org"] {
        precondition(!NearbyRequest.valid(wrong))
    }
    let session = DesktopSession(tool: tool, profile: try Profile("desk"))
    let radio = TestRadio()
    let search = session.nearby
    precondition(search.request == nil && search.codes.isEmpty && !search.ready && search.remaining == 0)
    let start = ContinuousClock.now
    search.start(.find, on: .wifi, using: radio)
    search.start(.announce, on: .ethernet, using: radio)
    precondition(radio.events.count == 1 && !search.ready && search.remaining == 90)
    precondition(search.request?.medium == .wifi && search.request?.code == nil)
    let retired = radio.events[0]
    retired(.browsing)
    let many = (0..<150).map { String(format: "H1-%012X", $0) }
    retired(.found(Array(many.reversed()) + ["other", code, code]))
    precondition(search.ready && search.codes == Array(many.prefix(32)))
    retired(.found([code, code, "H1-not-a-code"]))
    precondition(search.codes == [code])
    retired(.found([]))
    precondition(search.codes.isEmpty)
    search.tick(start + .seconds(80))
    precondition((10...11).contains(search.remaining))
    search.tick(start + .seconds(91))
    precondition(!search.ready && search.remaining == 0 && radio.stops == 1 && !search.unavailable)
    retired(.found([code]))
    search.stop()
    precondition(search.codes.isEmpty && radio.stops == 1)

    search.start(.announce, on: .ethernet, using: radio)
    guard let name = search.request?.code else { preconditionFailure("Missing announcement") }
    precondition(NearbyRequest.valid(name) && search.request?.medium == .ethernet)
    retired(.unavailable)
    radio.events[1](.advertised(name))
    precondition(search.ready && search.codes.isEmpty)
    radio.events[1](.advertised(name + " (2)"))
    precondition(search.unavailable && search.request == nil && radio.stops == 2)
    search.start(.announce, on: .ethernet, using: radio)
    precondition(search.request?.code != name && !search.unavailable)
    session.invalidate()
    precondition(search.request == nil && radio.stops == 3)
    search.start(.find, on: .wifi, using: radio)
    radio.events[3](.browsing)
    radio.events[3](.found([code]))
    await session.select(try Profile("studio"))
    precondition(search.request == nil && search.codes.isEmpty && radio.stops == 4)
    let owner = Owner(session: session)
    search.start(.announce, on: .wifi, using: radio)
    owner.sleeping()
    radio.events[4](.browsing)
    precondition(search.request == nil && radio.stops == 5 && !search.unavailable)
    radio.automatic = .unavailable
    search.start(.find, on: .wifi, using: radio)
    precondition(search.unavailable && search.request == nil && radio.stops == 6)
    radio.failed = true
    search.start(.announce, on: .wifi, using: radio)
    precondition(search.unavailable && !search.ready && search.request == nil && radio.stops == 6)
    let (file, pins) = try await sampleInvitation(tool)
    let reviewed = try await tool.inspectInvitation(file, input: pins)
    precondition(reviewed.phase == .pending && !session.guild.connected)
}
