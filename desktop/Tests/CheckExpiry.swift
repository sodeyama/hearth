import Foundation

@MainActor
func checkExpiry(_ tool: Tool) async throws {
    let instant = ContinuousClock.now
    let start = Date(timeIntervalSince1970: 100)
    let offer = Advertisement(owner: .init(member: "test@example.test", key: "key",
                                           guild: .init(domain: "example.test", key: "broker")),
                              disclosure: .init(label: "Reserved for a test", runtime: "test",
                                                memory_gib: nil, free: true),
                              slot: "slot", observed_ms: 100000, expires_ms: 104000, revision: 1, sequence: 1)
    let view = MemberView(stamp: .init(wall: start, uptime: instant), jobs: nil, credit: nil,
                          inventory: nil, directory: .init(rows: [offer], next: nil))
    func visible(_ wall: Double, _ ticks: Double) -> Bool {
        !view.offers(at: start.addingTimeInterval(wall), now: instant + .seconds(ticks)).isEmpty
    }
    precondition(visible(0, 0) && visible(3.8, 3.9))
    precondition(!visible(4, 4) && !visible(4, 3.5) && !visible(3.5, 4))
    precondition(!visible(-1, 0) && !visible(3, 0) && !visible(0, 3))
    precondition(view.stamp.upperBound(at: start.addingTimeInterval(45), now: instant + .seconds(45)) == nil)
    let link = GuildLink()
    await link.resolve(try await tool.inspect(Profile("studio")), tool: tool)
    precondition(link.destination == nil && !link.connected && link.view == nil)
    let unselected = Destination(profile: try Profile("different"), revision: 1, target: "unknown",
                                 address: "http://127.0.0.1", privateControl: false)
    link.connect(unselected, tool: tool, seconds: 5)
    link.select("slot")
    precondition(!link.connected && link.selection == nil)
}
