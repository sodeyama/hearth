import Foundation
import Observation

@MainActor
@Observable
final class RolloutForm {
    let catalog: RolloutCatalog
    var selected: String
    var name: String
    var author: String
    var guild: String
    var license: String
    var repository: String
    var answers: String
    var tokens: String
    var size: String
    var mode: Rollout.Mode?

    init(catalog: RolloutCatalog, initial: Rollout? = nil) {
        self.catalog = catalog
        let first = catalog.models[0]
        selected = initial?.model ?? first.id
        name = initial?.name ?? ""
        author = initial?.author ?? ""
        guild = initial?.guild ?? ""
        license = initial?.license ?? ""
        repository = initial?.publish_target ?? ""
        answers = String(initial?.rollouts_per_prompt ?? first.rollouts_per_prompt)
        tokens = String(initial?.max_tokens ?? first.max_tokens)
        size = String(initial?.shard_size ?? first.shard_size)
        mode = initial?.mode
    }

    var model: RolloutCatalog.Model {
        catalog.models.first { $0.id == selected } ?? catalog.models[0]
    }

    var request: Rollout? {
        guard let mode, !name.isEmpty, !author.isEmpty, !guild.isEmpty, !repository.isEmpty,
              !license.isEmpty, let samples = UInt32(answers), (1...256).contains(samples),
              let maxTokens = UInt32(tokens), (1...32768).contains(maxTokens),
              let shard = UInt32(size), shard > 0 else { return nil }
        return Rollout(name: name, author: author, guild: guild, license: license, publish_target: repository,
                       model: selected, dataset: model.dataset, rollouts_per_prompt: samples,
                       max_tokens: maxTokens, shard_size: shard, mode: mode)
    }
}
