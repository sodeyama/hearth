import Foundation

struct Preview: Identifiable, Sendable {
    struct Intent: Decodable, Equatable {
        let profile, target, request_id, intent_digest, action: String
        let roles, previous_roles: [Role]
        let approval_required: Bool
        let expires_at: Int64
        let changes: [PreferenceChange]
    }

    private struct Candidate: Decodable {
        let version: Int
        let base_revision: UInt64
        let intake: String
        let device_generation: UInt64?
    }

    private struct Diff: Decodable {
        let valid, approved: Bool
        let revision: UInt64
    }

    let profile: Profile
    let intent: Intent
    let revision: UInt64
    fileprivate let bytes: Data
    var id: String { intent.request_id }
    var expiry: Date { Date(timeIntervalSince1970: Double(intent.expires_at)) }

    fileprivate init(_ bytes: Data, for profile: Profile) throws {
        let decoder = JSONDecoder()
        let candidate = try decoder.decode(Candidate.self, from: bytes)
        let intent = try decoder.decode(Intent.self, from: bytes)
        guard candidate.version == 1, candidate.intake == "off", candidate.device_generation == nil,
              intent.profile == profile.name, !intent.approval_required,
              intent.target.wholeMatch(of: /[0-9a-f]{32}/) != nil,
              intent.request_id.wholeMatch(of: /[0-9a-f]{32}/) != nil,
              intent.intent_digest.wholeMatch(of: /[0-9a-f]{64}/) != nil,
              !intent.roles.isEmpty, Set(intent.roles).count == intent.roles.count else {
            throw ToolError.invalid
        }
        self.profile = profile
        self.intent = intent
        self.revision = candidate.base_revision
        self.bytes = bytes
    }

    func validate(diff bytes: Data, now: Date = .now) throws {
        let decoder = JSONDecoder()
        let diff = try decoder.decode(Diff.self, from: bytes)
        let echo = try decoder.decode(Intent.self, from: bytes)
        guard diff.valid, !diff.approved, diff.revision == revision, echo == intent,
              now < expiry else { throw ToolError.superseded }
    }
}

extension Tool {
    private func payload(_ args: [String], input: Data? = nil) async throws -> Data {
        let reply = try await output(args + ["--json"], input: input)
        struct Header: Decodable { let version: Int; let ok: Bool }
        let header = try JSONDecoder().decode(Header.self, from: reply)
        guard header.version == 1, header.ok,
              let root = try JSONSerialization.jsonObject(with: reply) as? [String: Any],
              let data = root["data"] as? [String: Any] else { throw ToolError.invalid }
        return try JSONSerialization.data(withJSONObject: data, options: [.sortedKeys])
    }

    func prepare(_ profile: Profile, roles: Set<Role>) async throws -> Preview {
        guard !roles.isEmpty else { throw ToolError.invalid }
        let list = roles.map(\.rawValue).sorted().joined(separator: ",")
        let bytes = try await payload(["setup", "plan", "--profile", profile.name, "--role", list,
                                       "--if-revision", "0"])
        let plan = try Preview(bytes, for: profile)
        guard plan.intent.action == "setup", plan.revision == 0, plan.intent.changes.isEmpty,
              plan.intent.previous_roles.isEmpty, Set(plan.intent.roles) == roles else {
            throw ToolError.invalid
        }
        try await compare(plan)
        return plan
    }

    func revise(_ saved: Preferences, edits: [Preference: PreferenceValue]) async throws -> Preview {
        guard !edits.isEmpty else { throw ToolError.invalid }
        let assignments = try edits.map { try $0.key.assignment($0.value) }.sorted()
        let bytes = try await payload(["config", "set", "--profile", saved.profile.name,
                                       "--if-revision", String(saved.revision)] + assignments)
        let plan = try Preview(bytes, for: saved.profile)
        let changes = plan.intent.changes
        guard plan.intent.action == "config", plan.intent.target == saved.target,
              plan.revision == saved.revision, plan.intent.roles == plan.intent.previous_roles,
              Set(plan.intent.roles) == saved.roles, changes.count == edits.count,
              Set(changes.map(\.key)) == Set(edits.keys),
              changes.allSatisfy({ !$0.reset && $0.activation == "worker_consent"
                  && $0.before == saved[$0.key] && $0.after == edits[$0.key] }) else {
            throw ToolError.invalid
        }
        try await compare(plan)
        return plan
    }

    private func compare(_ plan: Preview) async throws {
        let bytes = try await payload(["config", "diff", "--profile", plan.profile.name,
                                       "--plan", "-"], input: plan.bytes)
        try plan.validate(diff: bytes)
    }

    func save(_ plan: Preview, for selected: Profile) async throws -> Diagnosis {
        struct Receipt: Decodable {
            let profile, status, intake, request_id: String
            let roles: [Role]
            let revision: UInt64
            let changed: Bool
        }
        guard selected == plan.profile, plan.expiry > Date.now else { throw ToolError.superseded }
        try await compare(plan)
        let saved: Receipt
        do {
            saved = try await call([plan.intent.action, "apply", "--profile", selected.name,
                                    "--plan", "-"], input: plan.bytes)
        } catch {
            saved = try await call(["operation", "status", plan.id, "--profile", selected.name])
        }
        guard saved.profile == selected.name, saved.request_id == plan.id, saved.status == "saved",
              saved.intake == "off", saved.roles == plan.intent.roles,
              saved.revision == plan.revision + (saved.changed ? 1 : 0) else { throw ToolError.invalid }
        let current = try await inspect(selected)
        guard current.revision == saved.revision, current.target == plan.intent.target,
              current.roles == Set(saved.roles) else { throw ToolError.superseded }
        if !plan.intent.changes.isEmpty {
            let reread = try await preferences(for: current)
            guard plan.intent.changes.allSatisfy({ reread[$0.key] == $0.after }) else {
                throw ToolError.superseded
            }
        }
        return current
    }
}
