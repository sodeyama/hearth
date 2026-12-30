import Foundation

struct Estimate: Decodable, Sendable {
    let primitive: String
    let shards: UInt32
    let peers: Bool
    let estimated_ncu: Double
    let license: String
}

extension Tool {
    func validateFile(_ url: URL) async throws -> Estimate {
        guard url.isFileURL, url.pathExtension.lowercased() == "toml" else { throw ToolError.invalid }
        let attributes = try url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey])
        guard attributes.isRegularFile == true, attributes.isSymbolicLink == false,
              let size = attributes.fileSize, (1...262144).contains(size) else { throw ToolError.invalid }
        struct Result: Decodable { let manifest: Estimate }
        let raw = try await output(["validate", url.path, "--json"])
        let result: Result = try Self.parseMember(raw)
        let quote = result.manifest
        guard quote.shards > 0, quote.estimated_ncu.isFinite, quote.estimated_ncu > 0,
              !quote.license.isEmpty else { throw ToolError.invalid }
        return quote
    }
}
