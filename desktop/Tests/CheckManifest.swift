import Foundation

@MainActor
func checkManifest(_ tool: Tool) async throws {
    let examples = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
        .appending(path: "examples", directoryHint: .isDirectory)
    let trial = try await tool.validateFile(examples.appending(path: "dry-run.hearth.toml"))
    precondition(trial.shards == 4 && trial.estimated_ncu == 4 && !trial.peers)
    let model = try await tool.validateFile(examples.appending(path: "gsm-hard-small.hearth.toml"))
    precondition(model.primitive == "rl.rollout" && model.shards == 40 && model.license == "Apache-2.0")
    let invalid = tool.home.appending(path: "incomplete.toml")
    try Data("kind = \"AsyncJob\"".utf8).write(to: invalid)
    await expect(.refused) { _ = try await tool.validateFile(invalid) }
    let linked = tool.home.appending(path: "link.toml")
    try FileManager.default.createSymbolicLink(at: linked, withDestinationURL: invalid)
    await expect(.invalid) { _ = try await tool.validateFile(linked) }
    await expect(.invalid) { _ = try await tool.validateFile(tool.executable) }
}
