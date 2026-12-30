import Foundation

extension TimeWindow {
    func includes(_ date: Date) -> Bool {
        guard (-720...840).contains(utc_offset_minutes),
              let zone = TimeZone(secondsFromGMT: utc_offset_minutes * 60) else { return false }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        let day = (calendar.component(.weekday, from: date) + 5) % 7 + 1
        let time = String(format: "%02d:%02d", calendar.component(.hour, from: date),
                          calendar.component(.minute, from: date))
        if start < end { return days.contains(day) && start <= time && time < end }
        if start == end { return false }
        return (days.contains(day) && start <= time)
            || (days.contains(day == 1 ? 7 : day - 1) && time < end)
    }
}

enum Heat: Int, Sendable { case nominal, fair, serious, critical }
enum Pressure: Sendable { case normal, warning, critical }

struct Sample: Sendable {
    let date: Date
    let power: Bool?
    let heat: Heat?
    let idleSeconds: Int?
    let cpu: Int?
    let pressure: Pressure?

    enum Issue: Equatable {
        case schedule, power, thermal, cpu, allowance, memory, awayPolicy, usage, pressureUnknown
        case noSignal(Preference)
    }

    func issues(_ limits: Preferences) -> [Issue] {
        var result: [Issue] = []
        if case .windows(let windows) = limits[.schedule],
           !windows.contains(where: { $0.includes(date) }) { result.append(.schedule) }
        if limits[.ac] == .flag(true), power != true {
            result.append(power == false ? .power : .noSignal(.ac))
        }
        if let heat, case .level(let level) = limits[.thermal] {
            if heat.rawValue >= (level == "fair" ? Heat.fair : .serious).rawValue {
                result.append(.thermal)
            }
        } else { result.append(.noSignal(.thermal)) }
        if case .count(let maximum) = limits[.load] {
            if let cpu {
                if cpu >= maximum { result.append(.cpu) }
            } else { result.append(.noSignal(.load)) }
        }
        if limits[.idle] == .flag(true) {
            result.append(idleSeconds == nil ? .noSignal(.idle) : .awayPolicy)
        }
        if let pressure {
            if pressure != .normal { result.append(.memory) }
        } else { result.append(.pressureUnknown) }
        result.append(limits[.daily] == .count(0) ? .allowance : .usage)
        return result
    }
}
