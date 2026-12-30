import Darwin
import Foundation

struct Transfer: Equatable, Identifiable, Sendable {
    let id = UUID()
    let destination: Destination
    let job: String
}

extension GuildLink {
    func fetch(_ job: Experiment, into path: URL, tool: Tool) async throws {
        guard connected, let target = destination, transfer == nil,
              let current = view?.jobs?.first(where: { $0.id == job.id }),
              current.valid, current.artifact_ready, current.state == .closed,
              path.isFileURL, !path.hasDirectoryPath, path.pathExtension.lowercased() == "jsonl" else {
            throw ToolError.unavailable
        }
        let request = Transfer(destination: target, job: current.id)
        transfer = request
        defer {
            if transfer == request {
                transfer = nil
                downloadTask = nil
            }
        }
        let manager = FileManager.default
        let folder = path.deletingLastPathComponent().appending(path: ".hearth-\(request.id.uuidString)")
        let file = folder.appending(path: "download.jsonl")
        guard !manager.fileExists(atPath: path.path), mkdir(folder.path, 0o700) == 0 else {
            throw ToolError.refused
        }
        defer {
            unlink(file.path)
            unlink(file.path + ".partial")
            rmdir(folder.path)
        }
        try await check(request, tool: tool)
        let jobs = try await tool.experiments(target)
        guard transfer == request, jobs.contains(where: {
            $0.id == job.id && $0.state == .closed && $0.artifact_ready
        }) else { throw ToolError.superseded }
        let download = Task {
            try await tool.output(["fetch", "--profile", target.profile.name, "--broker", target.address,
                                   current.id, "--out", file.path], timeout: .seconds(120))
        }
        downloadTask = download
        _ = try await withTaskCancellationHandler {
            try await download.value
        } onCancel: { download.cancel() }
        try await check(request, tool: tool)
        try Task.checkCancellation()
        guard transfer == request, chmod(file.path, 0o600) == 0,
              renamex_np(file.path, path.path, UInt32(RENAME_EXCL)) == 0 else {
            throw ToolError.refused
        }
    }

    private func check(_ request: Transfer, tool: Tool) async throws {
        let target = request.destination
        let report = try await tool.inspect(target.profile)
        guard target.matches(report), try await tool.destination(report) == target,
              connected, transfer == request, destination == target else { throw ToolError.superseded }
    }
}
