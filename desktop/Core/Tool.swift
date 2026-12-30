import Foundation
import Darwin

enum ToolError: Error {
    case profile, unavailable, incompatible, refused, deadline, oversized, invalid, superseded
}

struct Profile: Hashable, Sendable {
    let name: String

    init(_ name: String) throws {
        guard name.wholeMatch(of: /[A-Za-z0-9][A-Za-z0-9_.-]{0,63}/) != nil else {
            throw ToolError.profile
        }
        self.name = name
    }
}

private struct Envelope<Contents: Decodable>: Decodable {
    let version: Int
    let ok: Bool
    let data: Contents
}

struct Tool: Sendable {
    let executable: URL
    let home: URL

    static var bundled: Self {
        Self(executable: Bundle.main.bundleURL.appending(path: "Contents/Helpers/hearth"),
             home: FileManager.default.homeDirectoryForCurrentUser)
    }

    func checkVersion() async throws {
        struct Help: Decodable {
            struct Versions: Decodable {
                let profile_format, local_stop_version, worker_diagnostics_version, plan_version: Int
                let managed_intake: Bool
            }
            let capabilities: Versions
        }
        let help: Help = try await call(["-h"])
        let v = help.capabilities
        guard v.profile_format == 1, v.plan_version == 1, v.worker_diagnostics_version == 1,
              v.local_stop_version == 1, !v.managed_intake else { throw ToolError.incompatible }
    }

    func call<Value: Decodable & Sendable>(_ args: [String], input: Data? = nil) async throws -> Value {
        let output = try await output(args + ["--json"], input: input)
        guard let reply = try? JSONDecoder().decode(Envelope<Value>.self, from: output),
              reply.version == 1, reply.ok else { throw ToolError.invalid }
        return reply.data
    }

    func output(_ args: [String], input: Data? = nil, timeout: Duration = .seconds(12),
                limit: Int = 2_097_152) async throws -> Data {
        try Task.checkCancellation()
        let child = Task.detached(priority: .utility) {
            try self.invoke(args, input: input, timeout: timeout, limit: limit)
        }
        return try await withTaskCancellationHandler {
            try await child.value
        } onCancel: { child.cancel() }
    }

    private func invoke(_ args: [String], input: Data?, timeout: Duration, limit: Int) throws -> Data {
        guard FileManager.default.isExecutableFile(atPath: executable.path) else {
            throw ToolError.unavailable
        }
        let job = Process()
        job.executableURL = executable
        job.currentDirectoryURL = home
        job.environment = ["HOME": home.path, "LC_ALL": "C", "PATH": "/usr/bin:/bin"]
        job.arguments = args
        let reply = Pipe()
        let source = reply.fileHandleForReading
        guard fcntl(source.fileDescriptor, F_SETFL, O_NONBLOCK) == 0 else {
            throw ToolError.unavailable
        }
        job.standardOutput = reply.fileHandleForWriting
        job.standardError = FileHandle.nullDevice
        let request = Pipe()
        job.standardInput = input == nil ? FileHandle.nullDevice : request.fileHandleForReading
        let sink = request.fileHandleForWriting
        if let input {
            guard input.count <= 8192, fcntl(sink.fileDescriptor, F_SETNOSIGPIPE, 1) == 0,
                  fcntl(sink.fileDescriptor, F_SETFL, O_NONBLOCK) == 0 else {
                throw ToolError.oversized
            }
        }
        let deadline = ContinuousClock.now + timeout
        try Task.checkCancellation()
        do { try job.run() } catch { throw ToolError.unavailable }
        defer { if job.isRunning { job.terminate() } }
        try reply.fileHandleForWriting.close()
        try request.fileHandleForReading.close()
        if let input { try sink.write(contentsOf: input) }
        try sink.close()

        var bytes = Data()
        var buffer = [UInt8](repeating: 0, count: 16_384)
        while true {
            try Task.checkCancellation()
            guard ContinuousClock.now < deadline else { throw ToolError.deadline }
            let n = read(source.fileDescriptor, &buffer, buffer.count)
            if n > 0 {
                guard n <= limit - bytes.count else { throw ToolError.oversized }
                bytes.append(contentsOf: buffer.prefix(n))
            } else if n == 0 && !job.isRunning {
                break
            } else if n < 0 && errno != EAGAIN && errno != EINTR {
                throw ToolError.invalid
            } else {
                usleep(10_000)
            }
        }
        guard job.terminationReason == .exit, job.terminationStatus == 0 else { throw ToolError.refused }
        return bytes
    }
}
