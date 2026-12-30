import Foundation

struct MemberGuild: Equatable, Codable, Sendable {
    var domain = ""
    var key = ""

    var valid: Bool { InvitationInput.domain(domain) && Self.valid(key) }

    static func valid(_ key: String) -> Bool {
        key.wholeMatch(of: /ed25519:[0-9a-f]{64}/) != nil
    }
}

struct MemberInput: Equatable, Sendable {
    struct Partner: Equatable, Identifiable, Sendable {
        let id = UUID()
        var guild = MemberGuild()
    }
    var identity: URL? { didSet { if oldValue != identity { resetAudience() } } }
    var home = MemberGuild() { didSet { if oldValue != home { resetAudience() } } }
    var confirmedEmpty = false
    var partners: [Partner] = []

    mutating func resetAudience() {
        confirmedEmpty = false
        partners = []
    }

    static func local(_ file: URL) -> Bool {
        file.isFileURL && (file.host == nil || file.host == "") && file.path.hasPrefix("/") &&
            file.path.utf8.count <= 4096 && !file.path.utf8.contains(0)
    }

    var audience: [MemberGuild] {
        partners.map(\.guild).sorted { $0.domain < $1.domain }
    }

    func payload(plan: Bool) throws -> Data {
        struct Pins: Encodable {
            let guild, broker_key: String
            let partners: [MemberGuild]?
        }
        guard home.valid, let identity, Self.local(identity) else { throw ToolError.invalid }
        if plan {
            guard partners.count <= 32, confirmedEmpty == partners.isEmpty,
                  partners.allSatisfy({ $0.guild.valid }),
                  Set(audience.map(\.domain) + [home.domain]).count == partners.count + 1,
                  Set(audience.map(\.key) + [home.key]).count == partners.count + 1 else {
                throw ToolError.invalid
            }
        }
        let bytes = try JSONEncoder().encode(Pins(guild: home.domain, broker_key: home.key,
                                                   partners: plan ? audience : nil))
        guard bytes.count <= 8192 else { throw ToolError.oversized }
        return bytes
    }
}

struct MemberApplication: Codable, Sendable {
    let id, handle, member_key: String
    let home: MemberGuild
    let audience: [MemberGuild]
    let issued, expires: Int64
}

struct MembershipReview: Sendable {
    let input: MemberInput
    let application: MemberApplication
    let reference: String
    let observed: Date
    let deadline: ContinuousClock.Instant

    init(input: MemberInput, application: MemberApplication, reference: String,
         started: Date, ended: Date, instant: ContinuousClock.Instant) throws {
        let start = Date(timeIntervalSince1970: Double(application.issued))
        let end = Date(timeIntervalSince1970: Double(application.expires))
        guard ended >= started, started.timeIntervalSince(start) < 1, start <= ended,
              end > ended, end.timeIntervalSince(start) == 86_400,
              application.id.wholeMatch(of: /[0-9a-f]{32}/) != nil,
              reference.wholeMatch(of: /[0-9a-f]{64}/) != nil,
              application.home == input.home, application.audience == input.audience,
              application.handle.utf8.count <= 256,
              application.handle.wholeMatch(of: /(?:github|orcid|domain):[A-Za-z0-9._\/-]+/) != nil,
              MemberGuild.valid(application.member_key),
              !([input.home] + input.audience).contains(where: { $0.key == application.member_key }) else {
            throw ToolError.invalid
        }
        _ = try input.payload(plan: true)
        self.input = input
        self.application = application
        self.reference = reference
        observed = ended
        deadline = instant.advanced(by: .seconds(end.timeIntervalSince(ended)))
    }

    func current(at now: Date = .now, instant: ContinuousClock.Instant = .now) -> Bool {
        now >= observed && now.timeIntervalSince1970 < Double(application.expires) && instant < deadline
    }

    func accepts(_ confirmation: String, reviewed: Bool) -> Bool {
        reviewed && confirmation == reference && current()
    }
}

struct MemberDecision: Sendable {
    enum Choice: String, Decodable, Sendable { case approve, decline }
    let outcome: Choice
    let reference: String
    let decided: Date
}
