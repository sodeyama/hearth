import Foundation

@MainActor
func sampleMemberInput(_ tool: Tool) async throws -> MemberInput {
    let (file, pins) = try await sampleInvitation(tool)
    let key = file.deletingLastPathComponent().appending(path: "member identity.key")
    _ = try await tool.output(["keygen", "--handle", "github:reader", "--guild", pins.guild, "--out", key.path])
    return MemberInput(identity: key, home: .init(domain: pins.guild, key: pins.localKey),
                       partners: [.init(guild: .init(domain: "west.example", key: pins.peerKey))])
}

@MainActor
func checkMembership(_ tool: Tool) async throws {
    var entry = try await sampleMemberInput(tool)
    precondition(!MemberInput.local(URL(string: "file://example.org/member.key")!))
    precondition(!MemberInput.local(URL(string: "https://example.org/member.key")!))
    let review = try await tool.reviewMembership(entry)
    precondition(review.application.handle == "github:reader" && review.application.home == entry.home)
    precondition(review.application.audience == entry.audience && review.current())
    precondition(!review.current(at: review.observed.addingTimeInterval(-1)))
    precondition(!review.current(at: Date(timeIntervalSince1970: Double(review.application.expires))))
    precondition(!review.current(instant: review.deadline))
    let root = entry.identity!.deletingLastPathComponent()
    let output = root.appending(path: "request.json")
    func sign(_ ref: String, _ consent: Bool) async throws {
        try await tool.signMembership(review, confirmation: ref, reviewed: consent, destination: output)
    }
    await expect(.invalid) { try await sign("wrong", true) }
    await expect(.invalid) { try await sign(review.reference, false) }
    precondition(!FileManager.default.fileExists(atPath: output.path))
    try await sign(review.reference, true)
    let bytes = try Data(contentsOf: output)
    precondition(!String(decoding: bytes, as: UTF8.self).contains("secret_key"))
    await expect(.refused) { try await sign(review.reference, true) }
    let unchanged = try Data(contentsOf: output)
    precondition(unchanged == bytes)
    let wrong = root.appending(path: "wrong decision.json")
    try bytes.write(to: wrong, options: .withoutOverwriting)
    await expect(.refused) { _ = try await tool.verifyMembership(entry, application: output, decision: wrong) }
    entry.partners.append(entry.partners[0])
    await expect(.invalid) { _ = try entry.payload(plan: true) }
    entry.partners.removeAll()
    await expect(.invalid) { _ = try entry.payload(plan: true) }
    entry.confirmedEmpty = true
    let empty = try await tool.reviewMembership(entry)
    precondition(empty.application.audience.isEmpty)
    entry.home.domain = "other.example"
    precondition(entry.partners.isEmpty && !entry.confirmedEmpty)
    entry.confirmedEmpty = true
    await expect(.refused) { _ = try await tool.reviewMembership(entry) }
    var another = review.input
    another.home.key = review.input.partners[0].guild.key
    precondition(another.partners.isEmpty && !another.confirmedEmpty)
    another = review.input
    another.identity = nil
    precondition(another.partners.isEmpty && !another.confirmedEmpty)
    let otherKey = try await sampleMemberInput(tool)
    let moved = root.appending(path: "previous.key")
    try FileManager.default.moveItem(at: entry.identity!, to: moved)
    try FileManager.default.moveItem(at: otherKey.identity!, to: entry.identity!)
    let newFile = root.appending(path: "changed.json")
    await expect(.refused) {
        try await tool.signMembership(review, confirmation: review.reference, reviewed: true, destination: newFile)
    }
    precondition(!FileManager.default.fileExists(atPath: newFile.path))
}
