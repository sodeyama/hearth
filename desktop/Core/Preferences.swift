import Foundation

struct TimeWindow: Codable, Equatable, Sendable {
    var days: [Int]
    var start, end: String
    var utc_offset_minutes: Int
}

enum Preference: String, CaseIterable, Decodable, Sendable {
    case ac = "worker.ac_only"
    case idle = "worker.idle_only"
    case daily = "worker.daily_minutes"
    case budget = "worker.memory_budget_mib"
    case slots = "worker.slots"
    case thermal = "worker.thermal_stop"
    case load = "worker.load_limit"
    case schedule = "worker.schedule"

    func assignment(_ value: PreferenceValue) throws -> String {
        let setting: String
        switch (self, value) {
        case (.ac, .flag(let enabled)), (.idle, .flag(let enabled)):
            setting = String(enabled)
        case (.daily, .count(let n)) where (0...1440).contains(n),
             (.budget, .count(let n)) where (1...Int(UInt32.max)).contains(n),
             (.load, .count(let n)) where (1...100).contains(n),
             (.slots, .count(let n)) where n == 1:
            setting = String(n)
        case (.thermal, .level(let level)) where ["serious", "fair"].contains(level):
            setting = level
        case (.schedule, .windows(let windows)) where windows.count <= 1:
            for window in windows {
                guard !window.days.isEmpty, window.days.count <= 7,
                      window.days.allSatisfy({ (1...7).contains($0) }),
                      Set(window.days).count == window.days.count,
                      (-720...840).contains(window.utc_offset_minutes),
                      [window.start, window.end].allSatisfy({
                          $0.wholeMatch(of: /([01][0-9]|2[0-3]):[0-5][0-9]/) != nil
                      }), window.start != window.end else { throw ToolError.invalid }
            }
            setting = String(decoding: try JSONEncoder().encode(windows), as: UTF8.self)
        default: throw ToolError.invalid
        }
        return rawValue + "=" + setting
    }
}

enum PreferenceValue: Decodable, Equatable, Sendable {
    case flag(Bool), count(Int), level(String), windows([TimeWindow])

    init(from decoder: Decoder) throws {
        let data = try decoder.singleValueContainer()
        if let value = try? data.decode(Bool.self) { self = .flag(value) }
        else if let value = try? data.decode(Int.self) { self = .count(value) }
        else if let value = try? data.decode(String.self) { self = .level(value) }
        else { self = .windows(try data.decode([TimeWindow].self)) }
    }
}

struct PreferenceChange: Decodable, Equatable, Identifiable {
    let key: Preference
    let before: PreferenceValue?
    let after: PreferenceValue
    let activation: String
    let reset: Bool
    var id: Preference { key }
}

struct Preferences: Sendable {
    struct Item: Decodable, Identifiable {
        enum CodingKeys: String, CodingKey { case key, value, redacted, activation, storage_only, stored }
        let key: Preference?
        let value: PreferenceValue?
        let stored: Bool
        var id: Preference? { key }

        init(from decoder: Decoder) throws {
            let object = try decoder.container(keyedBy: CodingKeys.self)
            key = Preference(rawValue: try object.decode(String.self, forKey: .key))
            stored = try object.decode(Bool.self, forKey: .stored)
            if key != nil {
                guard try !object.decode(Bool.self, forKey: .redacted),
                      try object.decode(Bool.self, forKey: .storage_only),
                      try object.decode(String.self, forKey: .activation) == "worker_consent" else {
                    throw ToolError.invalid
                }
                value = try object.decodeIfPresent(PreferenceValue.self, forKey: .value)
            } else { value = nil }
        }
    }

    let profile: Profile
    let target: String
    let revision: UInt64
    let roles: Set<Role>
    let items: [Item]

    subscript(_ key: Preference) -> PreferenceValue? {
        items.first(where: { $0.key == key })?.value
    }
}

extension Tool {
    func preferences(for diagnosis: Diagnosis) async throws -> Preferences {
        struct Listing: Decodable {
            let profile, target, view: String
            let revision: UInt64
            let settings: [Preferences.Item]
        }
        guard diagnosis.worker != nil else { throw ToolError.invalid }
        let profile = try Profile(diagnosis.profile)
        let list: Listing = try await call(["config", "list", "--effective", "--profile", profile.name])
        let items = list.settings.filter { $0.key != nil }
        guard list.profile == profile.name, list.target == diagnosis.target,
              list.revision == diagnosis.revision, list.view == "profile_defaults",
              items.count == Preference.allCases.count,
              Set(items.compactMap(\.key)) == Set(Preference.allCases) else {
            throw ToolError.superseded
        }
        return Preferences(profile: profile, target: list.target, revision: list.revision,
                           roles: diagnosis.roles, items: items)
    }
}
