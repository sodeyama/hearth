import Foundation

@MainActor
func sampleInvitation(_ tool: Tool) async throws -> (URL, InvitationInput) {
    let home = tool.home.appending(path: UUID().uuidString, directoryHint: .isDirectory)
    try FileManager.default.createDirectory(at: home, withIntermediateDirectories: false)
    let daemon = Tool(executable: tool.executable.deletingLastPathComponent().appending(path: "hearthd"),
                      home: home)
    func create(_ domain: String) async throws -> String {
        let config = home.appending(path: "\(domain).toml")
        let text = """
        domain="\(domain)"
        data_dir="\(domain)"
        approved_runtimes=[]
        listen="127.0.0.1:7717"
        """
        try text.write(to: config, atomically: true, encoding: .utf8)
        let bytes = try await daemon.output(["peer", "key", "--config", config.path])
        return String(decoding: bytes, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }
    let sender = try await create("west.example")
    let receiver = try await create("east.example")
    let file = home.appending(path: "invitation sample.json")
    _ = try await daemon.output([
        "invite", "propose", "--config", home.appending(path: "west.example.toml").path,
        "--origin", "https://west.example/", "--peer", "east.example", "--peer-key", receiver,
        "--peer-origin", "https://east.example/", "--out", file.path, "--json",
    ])
    return (file, InvitationInput(guild: "east.example", localKey: receiver, peerKey: sender))
}

@MainActor
func checkInvitation(_ tool: Tool) async throws {
    let (file, pins) = try await sampleInvitation(tool)
    let source = try Data(contentsOf: file)
    precondition(pins.ready && !InvitationInput().ready)
    for name in ["-.example", "LOCAL.example", "example", "a..b", "a.b.", String(repeating: "a", count: 64) + ".org"] {
        precondition(!InvitationInput.domain(name))
    }
    let report = try await tool.inspectInvitation(file, input: pins)
    precondition(report.phase == .pending && report.local.side == "recipient" && !report.peer.approved)
    let other = InvitationInput(guild: "west.example", localKey: pins.peerKey, peerKey: pins.localKey)
    let sent = try await tool.inspectInvitation(file, input: other)
    precondition(sent.local.side == "initiator" && report.reference == sent.reference)
    precondition(sent.local.fingerprint == report.peer.fingerprint)
    var wrong = pins
    wrong.peerKey = pins.localKey
    await expect(.invalid) { _ = try await tool.inspectInvitation(file, input: wrong) }
    wrong.peerKey = pins.peerKey
    wrong.guild = "west.example"
    await expect(.refused) { _ = try await tool.inspectInvitation(file, input: wrong) }
    let after = try Data(contentsOf: file)
    precondition(after == source)
    let observed = Date(timeIntervalSince1970: Double(report.inspected))
    let expires = Date(timeIntervalSince1970: Double(report.expires))
    precondition(report.displayed(at: expires.addingTimeInterval(-1)) == .pending)
    precondition(report.displayed(at: expires) == .expired)
    await expect(.invalid) { _ = try report.checked(for: other, start: observed, end: .now) }
    await expect(.invalid) { _ = try report.checked(for: pins, start: expires, end: expires) }
    let active = InvitationReport(source: "file", live: false, work_access: false,
                                  reference: report.reference, inspected: report.inspected,
                                  expires: report.expires, phase: .active, local: report.local, peer: report.peer)
    precondition(active.displayed(at: expires) == .active)
    await expect(.invalid) { _ = try active.checked(for: pins, start: observed, end: .now) }

    let review = InvitationReview()
    review.input = pins
    let started = AsyncStream<Void>.makeStream()
    let release = AsyncStream<Void>.makeStream()
    review.review { _ in
        started.continuation.yield()
        for await _ in release.stream { break }
        return report
    }
    let delayed = review.pending
    for await _ in started.stream { break }
    review.input = other
    review.input = pins
    release.continuation.finish()
    await delayed?.value
    precondition(!review.checking && review.report == nil)
    review.review { try await tool.inspectInvitation(file, input: $0) }
    await review.pending?.value
    precondition(review.phase == .pending && review.report?.reference == report.reference)
    review.tick(expires)
    precondition(review.phase == .expired)
    review.tick(observed)
    precondition(review.rejected && review.report == nil)
    try Data("{}".utf8).write(to: file)
    review.review { try await tool.inspectInvitation(file, input: $0) }
    await review.pending?.value
    precondition(review.rejected && review.report == nil && !review.checking)
    review.input.localKey = ""
    precondition(!review.rejected && review.phase == nil && !review.input.ready)
}
