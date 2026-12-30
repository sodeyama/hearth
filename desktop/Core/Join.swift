import Foundation
import Darwin

private struct JoinReply: Decodable {
    let version: Int
    let ok: Bool
    let state, reference: String
    let application: MemberApplication?
    let decision: MemberDecision.Choice?
    let decided: Int64?
}

extension Tool {
    private func join(_ action: String, _ input: MemberInput, _ args: [String]) async throws -> JoinReply {
        guard let identity = input.identity else { throw ToolError.invalid }
        let bytes = try input.payload(plan: action == "plan")
        let raw = try await output(["join", action, "--identity", identity.path, "--pins-stdin", "--json"] + args,
                                   input: bytes, limit: 32_768)
        guard let value = try? JSONDecoder().decode(JoinReply.self, from: raw),
              value.version == 1, value.ok, value.reference.wholeMatch(of: /[0-9a-f]{64}/) != nil else {
            throw ToolError.invalid
        }
        return value
    }

    private func withPlan<T: Sendable>(_ use: (URL) async throws -> T) async throws -> T {
        let folder = FileManager.default.temporaryDirectory.appending(path: "hearth-\(UUID().uuidString)")
        guard mkdir(folder.path, 0o700) == 0 else { throw ToolError.unavailable }
        let file = folder.appending(path: "request.plan")
        defer {
            unlink(file.path)
            rmdir(folder.path)
        }
        return try await use(file)
    }

    func reviewMembership(_ input: MemberInput) async throws -> MembershipReview {
        try await withPlan { plan in
            let start = Date.now
            let reply = try await join("plan", input, ["--out", plan.path])
            guard reply.state == "unsigned", let app = reply.application,
                  reply.decision == nil, reply.decided == nil else { throw ToolError.invalid }
            return try MembershipReview(input: input, application: app, reference: reply.reference,
                                    started: start, ended: .now, instant: .now)
        }
    }

    func signMembership(_ plan: MembershipReview, confirmation: String, reviewed: Bool,
                        destination: URL) async throws {
        guard MemberInput.local(destination), plan.accepts(confirmation, reviewed: reviewed) else {
            throw ToolError.invalid
        }
        try await withPlan { file in
            let body = try JSONEncoder().encode(plan.application)
            guard body.count <= 16_384 else { throw ToolError.oversized }
            try body.write(to: file, options: .withoutOverwriting)
            try Task.checkCancellation()
            guard plan.current() else { throw ToolError.superseded }
            let reply = try await join("sign", plan.input, [
                "--plan", file.path, "--approve", confirmation, "--out", destination.path,
            ])
            guard reply.state == "signed", reply.reference == plan.reference, reply.application == nil,
                  reply.decision == nil, reply.decided == nil else { throw ToolError.invalid }
        }
    }

    func verifyMembership(_ input: MemberInput, application: URL, decision: URL) async throws -> MemberDecision {
        guard MemberInput.local(application), MemberInput.local(decision), application != decision else { throw ToolError.invalid }
        let reply = try await join("verify", input, ["--application", application.path, "--decision", decision.path])
        guard reply.state == "verified_decision", reply.application == nil, let outcome = reply.decision,
              let seconds = reply.decided, seconds > 0,
              Double(seconds) <= Date.now.timeIntervalSince1970 else { throw ToolError.invalid }
        return MemberDecision(outcome: outcome, reference: reply.reference,
                              decided: Date(timeIntervalSince1970: Double(seconds)))
    }
}
