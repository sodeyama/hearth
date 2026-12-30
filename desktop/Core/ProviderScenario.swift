import Foundation

struct ProviderScenario: Equatable, Sendable {
    struct Hold: Equatable, Identifiable, Sendable {
        let id = UUID()
        var price = ""
        var maxOpen = 1
        var exposure = ""
    }

    var provider = ""
    var requester = ""
    var owner = false
    var operatorRule = false
    var exposure = ""
    var maxOpen = 1
    var price = ""
    var attempts = 3
    var delivered = "0"
    var writtenOff = "0"
    var owed = "0"
    var held: [Hold] = []

    var peer: String? {
        let parts = requester.split(separator: "@", omittingEmptySubsequences: false)
        guard parts.count == 2, parts[0].utf8.count <= 256,
              parts[0].wholeMatch(of: /(?:github|orcid|domain):[A-Za-z0-9._\/-]+/) != nil,
              InvitationInput.domain(String(parts[1])) else { return nil }
        return String(parts[1])
    }

    private func amount(_ text: String, positive: Bool = false) throws -> Double {
        guard text.wholeMatch(of: /[0-9]+(?:\.[0-9]+)?/) != nil, text.utf8.count <= 15,
              let value = Double(text), value.isFinite, value >= 0, !positive || value > 0 else {
            throw ToolError.invalid
        }
        return value
    }

    func payload() throws -> Data {
        guard let peer, peer != provider, InvitationInput.domain(provider),
              (1...32).contains(attempts), (1...Int(UInt32.max)).contains(maxOpen) else { throw ToolError.invalid }
        let holds: [[String: Any]] = try held.map {
            guard (1...Int(UInt32.max)).contains($0.maxOpen) else { throw ToolError.invalid }
            return ["price_ncu": try amount($0.price, positive: true), "max_open": $0.maxOpen,
                    "exposure_ncu": try amount($0.exposure)]
        }
        let counted = try amount(delivered)
        let forgiven = try amount(writtenOff)
        guard forgiven <= counted else { throw ToolError.invalid }
        let work = "rl.rollout"
        let account: [String: Any] = ["delivered_ncu": counted, "owed_ncu": try amount(owed),
                                      "written_off_ncu": forgiven, "held": holds]
        var body: [String: Any] = [
            "version": 1, "provider": provider, "requester": requester, "primitive": work,
            "account": account, "price_ncu": try amount(price, positive: true), "attempts": attempts,
        ]
        if owner {
            body["owner"] = ["recipient": requester, "primitive": work]
        }
        if operatorRule {
            var rule: [String: Any] = ["peer": peer, "primitive": work, "max_open": maxOpen]
            if !exposure.isEmpty { rule["exposure_ncu"] = try amount(exposure) }
            body["operator"] = rule
        }
        let bytes = try JSONSerialization.data(withJSONObject: body, options: .sortedKeys)
        guard bytes.count <= 8192 else { throw ToolError.oversized }
        return bytes
    }
}

struct ProviderReview: Decodable, Sendable {
    enum Reason: String, Decodable, Sendable {
        case missingOwner = "missing_owner", ownerScope = "owner_scope"
        case missingOperator = "missing_operator", operatorScope = "operator_scope"
        case creditUnset = "credit_unset", concurrent = "concurrent_limit", exposure = "exposure_limit"
        case allFit = "all_fit", unsupported
    }
    let source: String
    let live, work_access, applied, reserved: Bool
    let attempts, fit: Int
    let reason: Reason

    func matches(_ plan: ProviderScenario) -> Bool {
        guard source == "scenario", !live, !work_access, !applied, !reserved,
              (1...32).contains(attempts), attempts == plan.attempts,
              (0...attempts).contains(fit) else { return false }
        if !plan.owner { return reason == .missingOwner && fit == 0 }
        if !plan.operatorRule { return reason == .missingOperator && fit == 0 }
        if plan.exposure.isEmpty { return reason == .creditUnset && fit == 0 }
        let limit = plan.held.reduce(plan.maxOpen) { min($0, $1.maxOpen) }
        guard (1...Int(UInt32.max)).contains(limit) else { return false }
        let room = max(0, limit - plan.held.count)
        switch reason {
        case .allFit: return fit == attempts && fit <= room
        case .concurrent: return fit < attempts && fit == room
        case .exposure: return fit < attempts && fit < room
        default: return false
        }
    }
}

extension Tool {
    func reviewProvider(_ plan: ProviderScenario) async throws -> ProviderReview {
        let report: ProviderReview = try await call(["scope", "limits", "--input", "-"], input: plan.payload())
        guard report.matches(plan) else { throw ToolError.invalid }
        return report
    }
}
