import Foundation

@MainActor
func checkMember(_ tool: Tool) async throws {
    let row = try await tool.inspect(Profile("desk"))
    await expect(.unavailable) { _ = try await tool.destination(row) }
    let local = Destination(profile: try Profile(row.profile), revision: row.revision, target: row.target,
                            address: "http://127.0.0.1", privateControl: false)
    precondition(!local.matches(row))
    await expect(.unavailable) { _ = try await tool.devices(local) }
    await expect(.unavailable) { _ = try await tool.directory(local) }

    let fixture = """
        {"version":1,"ok":true,"id":"0123456789abcdef0123456789abcdef","state":"open",
         "shards":{"verified":3,"audited":2,"failed":0,"open":1,"total":4,"doubtful":1},
         "escrow":{"status":"locked","locked_ncu":1.75,"deadline":null,"problem":false,"reported":false},
         "artifact_ready":false,"assignment":null,"assignment_reason":"unsupported",
         "submitted_at":"2026-01-01T00:00:00Z","given_up":1}
        """
    func job(_ text: String) throws -> Experiment { try Tool.parseMember(Data(text.utf8)) }
    let original = try job(fixture)
    precondition(original.valid && original.shards.audited == 2 && original.given_up == 1)
    let inconsistent = try job(fixture.replacingOccurrences(of: "\"audited\":2", with: "\"audited\":4"))
    precondition(!inconsistent.valid)
    for invalid in ["", fixture + "{}", fixture.replacingOccurrences(of: "\"version\":1", with: "\"version\":2"),
                    fixture.replacingOccurrences(of: "\"ok\":true", with: "\"ok\":false")] {
        await expect(.invalid) { _ = try job(invalid) }
    }
}
