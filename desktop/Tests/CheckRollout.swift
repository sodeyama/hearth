import Foundation

func sampleRollout(_ mode: Rollout.Mode, model: String = "qwen-0.5b") -> Rollout {
    Rollout(name: "Draft \"1\"", author: "github:bob", guild: "home.example", license: "Apache-2.0",
            publish_target: "hf://datasets/bob/trial", model: model, dataset: "gsm-hard",
            rollouts_per_prompt: 4, max_tokens: 512, shard_size: 100, mode: mode)
}

@MainActor
func checkRollout(_ tool: Tool) async throws {
    let catalog = try await tool.rolloutCatalog()
    precondition(catalog.models.count == 2 && catalog.licenses.count >= 2)
    let session = DesktopSession(tool: tool)
    let fields = RolloutForm(catalog: catalog, initial: sampleRollout(.automatic))
    session.rolloutForm = fields
    fields.tokens = "0"
    session.guild.disconnect()
    precondition(session.rolloutForm?.tokens == "0" && fields.request == nil)
    fields.tokens = "512"
    precondition(fields.request == sampleRollout(.automatic))
    await session.select(try Profile("different"))
    precondition(session.rolloutForm == nil)
    for model in catalog.models {
        for mode in Rollout.Mode.allCases {
            let request = sampleRollout(mode, model: model.id)
            let review = try await tool.rollout(request, catalog: catalog)
            precondition(review.request == request && review.reply.mode == mode)
            precondition(review.cost.shards == 14 && review.reply.quote.answers == 5276)
            let file = tool.home.appending(path: "\(model.id)-\(mode.rawValue).hearth.toml")
            try review.file.save(to: file)
            let attributes = try FileManager.default.attributesOfItem(atPath: file.path)
            precondition(attributes[.posixPermissions] as? Int == 0o600)
            await expect(.refused) { try review.file.save(to: file) }
            await expect(.invalid) { _ = try DraftFile(file, expected: "wrong") }
            let saved = try DraftFile(file, expected: review.file.digest)
            precondition(saved.data == review.file.data)
            if mode == .guild {
                let estimate = try await tool.validateFile(file)
                precondition(!estimate.peers && estimate.estimated_ncu == review.cost.estimated_ncu)
            } else {
                await expect(.refused) { _ = try await tool.validateFile(file) }
            }
        }
    }
    var bad = sampleRollout(.guild)
    bad.publish_target = ""
    await expect(.refused) { _ = try await tool.rollout(bad, catalog: catalog) }
    bad.license = ""
    await expect(.invalid) { _ = try await tool.rollout(bad, catalog: catalog) }
    let path = tool.home.appending(path: "occupied.toml")
    let other = tool.home.appending(path: "not-yet-created")
    try FileManager.default.createSymbolicLink(at: path, withDestinationURL: other)
    let valid = try await tool.rollout(sampleRollout(.guild), catalog: catalog)
    await expect(.refused) { try valid.file.save(to: path) }
    precondition(!FileManager.default.fileExists(atPath: other.path))
}
