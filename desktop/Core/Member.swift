import Foundation

struct Destination: Equatable, Sendable {
    let profile: Profile
    let revision: UInt64
    let target: String
    let address: String
    let privateControl: Bool

    func matches(_ row: Diagnosis?) -> Bool {
        row?.profile == profile.name && row?.target == target && row?.revision == revision
            && row?.console?.credential == "present_unverified"
    }
}

struct Experiment: Decodable, Identifiable, Sendable {
    enum State: String, Decodable { case open, cancelling, closed }
    struct Counts: Decodable {
        let total, verified, audited, open, failed, doubtful: UInt32
    }

    struct Escrow: Decodable {
        enum Status: String, Decodable { case locked, settled, forfeited, released }
        let status: Status
        let locked_ncu: Double
        let deadline: String?
        let problem, reported: Bool
    }

    let id: String
    let state: State
    let shards: Counts
    let escrow: Escrow
    let artifact_ready: Bool
    let assignment_reason: String
    let submitted_at: String
    let given_up: UInt32

    var valid: Bool {
        id.wholeMatch(of: /[a-f0-9]{32}/) != nil && shards.total > 0
            && UInt64(shards.verified) + UInt64(shards.open) + UInt64(shards.failed) == UInt64(shards.total)
            && shards.audited <= shards.verified && shards.doubtful <= shards.verified
            && escrow.locked_ncu.isFinite && escrow.locked_ncu >= 0
            && assignment_reason == "unsupported"
    }
}

struct Balance: Decodable, Sendable {
    let balance_ncu, reserved_ncu: Double
    let open_cases: UInt64
    let suspended: Bool
}

struct Inventory: Decodable, Sendable {
    struct Device: Decodable, Identifiable {
        enum Presence: String, Decodable { case connected, stale, revoked, never_seen }
        struct Target: Decodable {
            let id: String
            let generation: UInt32
        }
        let target: Target
        let presence: Presence
        let last_seen: Int64?
        let local_name: String?
        let stop_revision, closed_through: UInt32

        var id: String { target.id }
    }

    let owner, scope: String
    let devices: [Device]
    let observed_at: Int64
    let process_termination_verified: Bool
}

struct Advertisement: Decodable, Identifiable, Sendable, Equatable {
    struct Owner: Decodable, Equatable {
        struct Guild: Decodable, Equatable { let domain, key: String }
        let member, key: String
        let guild: Guild
    }
    struct Terms: Decodable, Equatable {
        let label, runtime: String
        let memory_gib: UInt32?
        let free: Bool
    }
    let owner: Owner
    let disclosure: Terms
    let slot: String
    let observed_ms, expires_ms: Int64
    let revision, sequence: UInt32

    var id: String { slot }

    func continues(_ old: Advertisement) -> Bool {
        if self == old { return true }
        return owner == old.owner && slot == old.slot && revision == old.revision
            && sequence > old.sequence && observed_ms >= old.observed_ms && observed_ms < old.expires_ms
            && disclosure.runtime == old.disclosure.runtime && disclosure.label == old.disclosure.label
            && disclosure.memory_gib == old.disclosure.memory_gib
    }
}

struct Directory: Decodable, Sendable {
    let rows: [Advertisement]
    let next: String?
}

private struct MemberHeader: Decodable {
    let version: Int
    let ok: Bool
}

extension Tool {
    func destination(_ row: Diagnosis) async throws -> Destination {
        struct Target: Decodable {
            let profile, key, target, value: String
            let revision: UInt64
            let redacted: Bool
        }
        guard row.console?.credential == "present_unverified" else { throw ToolError.unavailable }
        let profile = try Profile(row.profile)
        let item: Target = try await call(["config", "get", "console.broker", "--effective", "--local",
                                           "--profile", profile.name])
        guard item.key == "console.broker", !item.redacted, item.profile == row.profile,
              item.target == row.target, item.revision == row.revision,
              let url = URLComponents(string: item.value), let host = url.host, !host.isEmpty,
              url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
              ["", "/"].contains(url.path),
              url.scheme == "https" || (url.scheme == "http" && ["127.0.0.1", "[::1]"].contains(host)) else {
            throw ToolError.invalid
        }
        return Destination(profile: profile, revision: item.revision, target: item.target,
                           address: item.value, privateControl: row.console?.broker_key_pinned == true)
    }

    private func memberRead<Value: Decodable & Sendable>(_ args: [String]) async throws -> Value {
        let bytes = try await output(args + ["--json"])
        return try Self.parseMember(bytes)
    }

    static func parseMember<Value: Decodable>(_ bytes: Data) throws -> Value {
        let decoder = JSONDecoder()
        guard let header = try? decoder.decode(MemberHeader.self, from: bytes), header.version == 1, header.ok,
              let result = try? decoder.decode(Value.self, from: bytes) else { throw ToolError.invalid }
        return result
    }

    func experiments(_ target: Destination) async throws -> [Experiment] {
        struct Progress: Decodable { let jobs: [Experiment] }
        let result: Progress = try await memberRead(["status", "--profile", target.profile.name])
        guard result.jobs.allSatisfy(\.valid), Set(result.jobs.map(\.id)).count == result.jobs.count else {
            throw ToolError.invalid
        }
        return result.jobs
    }

    func balance(_ target: Destination) async throws -> Balance {
        struct Credit: Decodable { let balance: Balance }
        let result: Credit = try await memberRead(["balance", "--profile", target.profile.name])
        guard result.balance.balance_ncu.isFinite, result.balance.reserved_ncu.isFinite,
              result.balance.reserved_ncu >= 0 else { throw ToolError.invalid }
        return result.balance
    }

    func devices(_ target: Destination) async throws -> Inventory {
        guard target.privateControl else { throw ToolError.unavailable }
        let result: Inventory = try await call(["devices", "--profile", target.profile.name])
        guard result.scope == "control-only", !result.process_termination_verified,
              Set(result.devices.map(\.id)).count == result.devices.count else { throw ToolError.invalid }
        return result
    }

    func directory(_ target: Destination, after: String? = nil) async throws -> Directory {
        struct Snapshot: Decodable {
            let observed_ms: Int64
            let directory: Directory
            let reserved: Bool
        }
        guard target.privateControl else { throw ToolError.unavailable }
        if let after, after.wholeMatch(of: /[a-f0-9]{32}/) == nil { throw ToolError.invalid }
        let page = after.map { ["--after", $0] } ?? []
        let result: Snapshot = try await memberRead(["network", "--profile", target.profile.name, "list"] + page)
        let rows = result.directory.rows
        guard !result.reserved, rows.count <= 100, Set(rows.map(\.id)).count == rows.count,
              rows.allSatisfy({ $0.observed_ms <= result.observed_ms && $0.expires_ms > result.observed_ms })
        else { throw ToolError.invalid }
        return result.directory
    }
}
