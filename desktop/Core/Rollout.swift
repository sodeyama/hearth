import CryptoKit
import Darwin
import Foundation

struct RolloutCatalog: Decodable, Sendable {
    struct Model: Decodable, Identifiable {
        let model, model_uri, model_revision, dataset, dataset_uri, dataset_sha256: String
        let dataset_items, min_vram_gb, rollouts_per_prompt, max_tokens, shard_size: UInt32
        let publication_deadline_hours: UInt32
        let ncu_per_shard, guild_spot_check_rate: Double
        let runtimes: [String]
        var id: String { model }

        var valid: Bool {
            ["qwen-0.5b", "qwen-7b"].contains(model) && dataset == "gsm-hard"
                && dataset_items > 0 && model_uri.hasPrefix("hf://") && dataset_uri.hasPrefix("hf://datasets/")
                && model_revision.wholeMatch(of: /[a-f0-9]{40}/) != nil
                && dataset_sha256.wholeMatch(of: /[a-f0-9]{64}/) != nil
                && !runtimes.isEmpty && runtimes.allSatisfy { $0.wholeMatch(of: /hearth\/(mlx-lm|vllm)@sha256:[0-9a-f]{64}/) != nil }
                && min_vram_gb > 0 && ncu_per_shard.isFinite && ncu_per_shard > 0
                && (1...168).contains(publication_deadline_hours) && (0.01...1).contains(guild_spot_check_rate)
        }
    }

    let models: [Model]
    let licenses: [String]
    let modes: [Rollout.Mode]
    let max_input_bytes: Int
}

struct Rollout: Encodable, Equatable, Sendable {
    enum Mode: String, Codable, CaseIterable, Sendable { case guild, named, automatic }
    var name, author, guild, license, publish_target: String
    let model, dataset: String
    var rollouts_per_prompt, max_tokens, shard_size: UInt32
    var mode: Mode
}

struct Cost: Decodable, Sendable {
    let shards: UInt32
    let writing_ncu, audit_ncu, estimated_ncu: Double

    var valid: Bool {
        shards > 0 && [writing_ncu, audit_ncu, estimated_ncu].allSatisfy { $0.isFinite && $0 > 0 }
            && abs(writing_ncu + audit_ncu - estimated_ncu) <= estimated_ncu * 1e-12
    }
}

struct RolloutReview: Sendable {
    struct Reply: Decodable {
        struct Quote: Decodable {
            let answers: UInt64
            let audit_rate: Double
            let escrow_ncu, enforced_cap_ncu: Double?
            let extra_scoring_possible: Bool
        }

        let state, manifest_sha256: String
        let mode: Rollout.Mode
        let quote: Quote
        let stored, reserved, submitted: Bool
    }

    let request: Rollout
    let reply: Reply
    let cost: Cost
    let file: DraftFile
}

struct DraftFile: Sendable {
    let data: Data
    let digest: String

    init(_ url: URL, expected: String) throws {
        let info = try url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey])
        guard info.isRegularFile == true, info.isSymbolicLink == false,
              let size = info.fileSize, (1...65536).contains(size) else { throw ToolError.invalid }
        data = try Data(contentsOf: url)
        digest = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        guard data.count == size, digest == expected, String(data: data, encoding: .utf8) != nil else {
            throw ToolError.invalid
        }
    }

    func save(to path: URL) throws {
        guard path.isFileURL, !path.hasDirectoryPath, path.pathExtension.lowercased() == "toml"
        else { throw ToolError.invalid }
        let folder = path.deletingLastPathComponent().appending(path: ".hearth-\(UUID().uuidString)")
        guard mkdir(folder.path, 0o700) == 0 else { throw ToolError.refused }
        let staged = folder.appending(path: "draft.toml")
        defer {
            unlink(staged.path)
            rmdir(folder.path)
        }
        try data.write(to: staged, options: .withoutOverwriting)
        guard chmod(staged.path, 0o600) == 0,
              renamex_np(staged.path, path.path, UInt32(RENAME_EXCL)) == 0 else {
            throw ToolError.refused
        }
    }
}

extension Tool {
    func rolloutCatalog() async throws -> RolloutCatalog {
        let data = try await output(["rollout", "--catalog", "--json"])
        let result: RolloutCatalog = try Self.parseMember(data)
        guard result.max_input_bytes == 8192, result.modes == Rollout.Mode.allCases,
              !result.models.isEmpty, result.models.allSatisfy(\.valid),
              Set(result.models.map(\.id)).count == result.models.count,
              !result.licenses.isEmpty, Set(result.licenses).count == result.licenses.count else {
            throw ToolError.incompatible
        }
        return result
    }

    func rollout(_ input: Rollout, catalog: RolloutCatalog) async throws -> RolloutReview {
        guard let model = catalog.models.first(where: { $0.id == input.model }),
              model.dataset == input.dataset, catalog.licenses.contains(input.license),
              input.shard_size > 0 else { throw ToolError.invalid }
        let folder = FileManager.default.temporaryDirectory.appending(path: "hearth-\(UUID().uuidString)")
        guard mkdir(folder.path, 0o700) == 0 else { throw ToolError.unavailable }
        let path = folder.appending(path: "review.toml")
        defer {
            unlink(path.path)
            rmdir(folder.path)
        }
        let data = try await output(["rollout", "--input", "-", "--out", path.path, "--json"],
                                    input: JSONEncoder().encode(input))
        struct Breakdown: Decodable { let quote: Cost }
        let result: RolloutReview.Reply = try Self.parseMember(data)
        let price: Breakdown = try Self.parseMember(data)
        let local = input.mode == .guild
        guard result.mode == input.mode, result.stored, !result.reserved, !result.submitted,
              result.state == (local ? "manifest" : "template"),
              price.quote.valid, price.quote.shards == 1 + (model.dataset_items - 1) / input.shard_size,
              result.quote.answers == UInt64(model.dataset_items) * UInt64(input.rollouts_per_prompt),
              result.quote.audit_rate == (local ? model.guild_spot_check_rate : 1),
              result.quote.extra_scoring_possible,
              result.quote.escrow_ncu == nil, result.quote.enforced_cap_ncu == nil else { throw ToolError.invalid }
        if local {
            let terms = try await validateFile(path)
            guard !terms.peers, terms.license == input.license, terms.primitive == "rl.rollout",
                  terms.shards == price.quote.shards, terms.estimated_ncu == price.quote.estimated_ncu
            else { throw ToolError.invalid }
        }
        return RolloutReview(request: input, reply: result, cost: price.quote,
                             file: try DraftFile(path, expected: result.manifest_sha256))
    }
}
