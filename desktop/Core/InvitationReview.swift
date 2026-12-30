import CryptoKit
import Foundation
import Observation

struct InvitationInput: Equatable, Sendable {
    var guild = ""
    var localKey = ""
    var peerKey = ""

    static func domain(_ value: String) -> Bool {
        let labels = value.split(separator: ".", omittingEmptySubsequences: false)
        return value.utf8.count <= 253 && labels.count >= 2 && labels.allSatisfy {
            $0.utf8.count <= 63 && !$0.hasPrefix("-") && !$0.hasSuffix("-") &&
                $0.wholeMatch(of: /[a-z0-9-]+/) != nil
        }
    }

    var ready: Bool {
        Self.domain(guild) && localKey != peerKey &&
            [localKey, peerKey].allSatisfy { $0.wholeMatch(of: /ed25519:[0-9a-f]{64}/) != nil }
    }
}

struct InvitationReport: Decodable, Sendable {
    enum Phase: String, Decodable, Sendable {
        case pending, agreed, active, closed, expired
    }

    struct Party: Decodable, Sendable {
        let side, domain, origin, fingerprint: String
        let approved, confirmed, ended: Bool

        func matches(_ key: String) -> Bool {
            let digest = SHA256.hash(data: Data(key.utf8)).map { String(format: "%02x", $0) }.joined()
            guard fingerprint == digest, InvitationInput.domain(domain),
                  ["initiator", "recipient"].contains(side),
                  origin.utf8.count <= 2048, origin.hasPrefix("https://"), origin.hasSuffix("/"),
                  origin.utf8.allSatisfy({ (33...126).contains($0) }),
                  let parts = URLComponents(string: origin), parts.scheme == "https",
                  parts.string == origin, parts.host?.isEmpty == false,
                  parts.user == nil, parts.password == nil, parts.percentEncodedPath == "/",
                  parts.query == nil, parts.fragment == nil else { return false }
            return true
        }
    }

    let source: String
    let live, work_access: Bool
    let reference: String
    let inspected, expires: Int64
    let phase: Phase
    let local, peer: Party

    func checked(for expected: InvitationInput, start: Date, end: Date) throws -> Self {
        guard expected.ready, source == "file", !live, !work_access,
              reference.wholeMatch(of: /[0-9a-f]{64}/) != nil,
              end >= start, inspected > 0, expires > 0, expires - inspected <= 86_400,
              Double(inspected) >= start.timeIntervalSince1970.rounded(.down),
              Double(inspected) <= end.timeIntervalSince1970,
              local.domain == expected.guild, peer.domain != local.domain, local.side != peer.side,
              local.origin != peer.origin, local.matches(expected.localKey), peer.matches(expected.peerKey)
        else { throw ToolError.invalid }
        let approvals = local.approved && peer.approved
        guard approvals || (!local.confirmed && !peer.confirmed) else { throw ToolError.invalid }
        let expectedPhase: Phase
        if local.ended || peer.ended { expectedPhase = .closed }
        else if local.confirmed && peer.confirmed { expectedPhase = .active }
        else if inspected >= expires { expectedPhase = .expired }
        else { expectedPhase = approvals ? .agreed : .pending }
        guard phase == expectedPhase else { throw ToolError.invalid }
        return self
    }

    func displayed(at date: Date) -> Phase? {
        guard date.timeIntervalSince1970 >= Double(inspected) else { return nil }
        if phase == .active || phase == .closed { return phase }
        return date.timeIntervalSince1970 >= Double(expires) ? .expired : phase
    }
}

extension Tool {
    func inspectInvitation(_ file: URL, input: InvitationInput) async throws -> InvitationReport {
        guard file.isFileURL, file.host == nil || file.host == "", file.path.hasPrefix("/"),
              file.path.utf8.count <= 4096, !file.path.utf8.contains(0), input.ready else { throw ToolError.invalid }
        let pins = try JSONEncoder().encode(["broker_key": input.localKey, "peer_key": input.peerKey])
        let start = Date.now
        let report: InvitationReport = try await call([
            "tui", "--invitation", file.path, "--guild", input.guild, "--pins-stdin", "--once",
        ], input: pins)
        return try report.checked(for: input, start: start, end: .now)
    }
}

@Observable @MainActor
final class InvitationReview {
    var input = InvitationInput() {
        didSet { if oldValue != input { reset() } }
    }
    private(set) var report: InvitationReport?
    private(set) var phase: InvitationReport.Phase?
    private(set) var checking = false
    private(set) var rejected = false
    private var token = UUID()
    private(set) var pending: Task<Void, Never>?
    private var last = Date.distantPast

    func reset() {
        token = UUID()
        pending?.cancel()
        pending = nil
        report = nil
        phase = nil
        checking = false
        rejected = false
    }

    func review(using read: @escaping @Sendable (InvitationInput) async throws -> InvitationReport) {
        reset()
        guard input.ready else { rejected = true; return }
        let expected = input
        let key = token
        checking = true
        pending = Task { [weak self] in
            guard !Task.isCancelled else { return }
            let result = try? await read(expected)
            guard let self, self.token == key, self.input == expected else { return }
            self.pending = nil
            self.checking = false
            self.report = result
            self.rejected = result == nil
            self.last = .distantPast
            self.tick(.now)
        }
    }

    func tick(_ now: Date) {
        guard let report else { return }
        guard now >= last, let next = report.displayed(at: now) else {
            reset()
            rejected = true
            return
        }
        last = now
        phase = next
    }
}
