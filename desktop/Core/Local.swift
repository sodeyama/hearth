import Foundation

enum Role: String, Decodable, CaseIterable, Sendable {
    case controller, worker, console
}

struct Diagnosis: Decodable, Sendable {
    struct Restrictions: Decodable {
        let supported: Bool
        let reservation, wake_fence, exclusive_pool, handoff: String
        let shutdown_bound_ms: Int?
    }

    struct Check: Decodable, Identifiable {
        let role: Role
        let state, next_action: String
        let missing: [String]
        let blocked_by: [String]?
        let managed_execution: Restrictions?
        let broker_key_pinned: Bool?
        let credential: String?
        let refresh_secs: Int?
        var id: Role { role }
    }

    let profile, target: String
    let revision: UInt64
    let network_checked: Bool
    let intake: String
    let checks: [Check]

    var roles: Set<Role> { Set(checks.map(\.role)) }
    var worker: Check? { checks.first { $0.role == .worker } }
    var console: Check? { checks.first { $0.role == .console } }
}

struct Stop: Sendable, Identifiable, Equatable {
    enum Mode: String, Sendable { case finish, now }

    let profile: Profile
    let mode: Mode
    let id = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
}

struct Sharing: Decodable, Sendable {
    struct Decision: Decodable {
        let id, mode, state: String
        let barrier: UInt32
        let check_reaped: Bool?
        let active_check: String?

        var exited: Bool {
            state == "exit_confirmed" && check_reaped == true && active_check != nil
        }
    }

    struct Check: Decodable {
        let phase: String
        let reaped: Bool?
    }

    let profile, supervisor, intake: String
    let revision: UInt64
    let barrier: UInt32
    let running: Bool?
    let age_secs: UInt64?
    let emergency_lock: String?
    let stop: Decision?
    let check: Check?

    func validate(_ selected: Profile, for request: Stop?) throws {
        guard selected.name == profile, intake == "off",
              stop.map({ $0.barrier <= barrier }) ?? true else { throw ToolError.invalid }
        if let request {
            guard selected == request.profile, let stop, stop.id == request.id,
                  stop.mode == request.mode.rawValue else { throw ToolError.invalid }
        }
    }
}

extension Tool {
    func inspect(_ profile: Profile) async throws -> Diagnosis {
        let row: Diagnosis = try await call(["doctor", "--profile", profile.name])
        guard row.profile == profile.name, row.revision > 0,
              row.target.wholeMatch(of: /[0-9a-f]{32}/) != nil, row.intake == "off",
              !row.network_checked, !row.checks.isEmpty, row.roles.count == row.checks.count,
              row.worker == nil || row.worker?.managed_execution?.supported == false else {
            throw ToolError.invalid
        }
        return row
    }

    func sharing(_ profile: Profile, request: Stop? = nil) async throws -> Sharing {
        guard request == nil || request?.profile == profile else { throw ToolError.profile }
        let select = request.map { ["--request-id", $0.id] } ?? []
        let row: Sharing = try await call(["sharing", "status", "--profile", profile.name] + select)
        try row.validate(profile, for: request)
        return row
    }

    func stop(_ request: Stop) async throws -> Sharing {
        let row: Sharing = try await call(["sharing", "stop", "--profile", request.profile.name,
                                           "--mode", request.mode.rawValue, "--request-id", request.id])
        try row.validate(request.profile, for: request)
        return row
    }
}
