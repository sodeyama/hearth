import Foundation
import Observation

struct NearbyRequest: Equatable, Sendable {
    enum Medium: Sendable { case wifi, ethernet }
    enum Action: Sendable { case find, announce }
    let medium: Medium
    let code: String?

    init(_ action: Action, on medium: Medium) {
        self.medium = medium
        code = action == .announce ? String(format: "H1-%012llX", UInt64.random(in: 0..<(1 << 48))) : nil
    }

    static func valid(_ name: String) -> Bool {
        name.utf8.count == 15 && name.wholeMatch(of: /H1-[0-9A-F]{12}/) != nil
    }

    static func collect(_ names: some Sequence<String>) -> [String] {
        var codes = Set<String>()
        for name in names where valid(name) {
            codes.insert(name)
            if codes.count > 32, let last = codes.max() { codes.remove(last) }
        }
        return codes.sorted()
    }
}

enum NearbyEvent: Sendable {
    case browsing
    case advertised(String)
    case found([String])
    case unavailable
}

@MainActor
protocol NearbyTransport {
    func start(_ request: NearbyRequest, until deadline: ContinuousClock.Instant,
               emit: @escaping @MainActor @Sendable (NearbyEvent) -> Void) throws -> @MainActor () -> Void
}

@Observable @MainActor
final class NearbySession {
    private(set) var request: NearbyRequest?
    private(set) var remaining = 0
    private(set) var ready = false
    private(set) var codes: [String] = []
    private(set) var unavailable = false

    private var deadline = ContinuousClock.now
    private var generation = UUID()
    private var cancel: (@MainActor () -> Void)?
    private var timer: Task<Void, Never>?

    func start(_ action: NearbyRequest.Action, on medium: NearbyRequest.Medium,
               using transport: any NearbyTransport) {
        guard request == nil else { return }
        let current = NearbyRequest(action, on: medium)
        let token = UUID()
        generation = token
        unavailable = false
        request = current
        remaining = 90
        let shutdownMargin = Duration.milliseconds(250)
        deadline = .now + .seconds(90) - shutdownMargin
        do {
            let close = try transport.start(current, until: deadline) { [weak self] event in
                self?.receive(event, token: token)
            }
            guard generation == token else { close(); return }
            cancel = close
            let limit = deadline
            timer = Task { [weak self] in
                while !Task.isCancelled, self?.generation == token {
                    let now = ContinuousClock.now
                    self?.tick(now)
                    guard now < limit else { break }
                    let next = min(limit, now + .milliseconds(250))
                    do { try await ContinuousClock().sleep(until: next) } catch { break }
                }
            }
        } catch {
            if generation == token { fail() }
        }
    }

    func stop() {
        generation = UUID()
        let close = cancel
        cancel = nil
        timer?.cancel()
        timer = nil
        request = nil
        remaining = 0
        ready = false
        codes = []
        unavailable = false
        close?()
    }

    func tick(_ now: ContinuousClock.Instant) {
        guard request != nil else { return }
        guard now < deadline else { stop(); return }
        let distance = now.duration(to: deadline).components
        let seconds = Int(distance.seconds) + (distance.attoseconds > 0 ? 1 : 0)
        remaining = min(remaining, seconds)
    }

    private func fail() {
        stop()
        unavailable = true
    }

    private func receive(_ event: NearbyEvent, token: UUID) {
        guard generation == token else { return }
        tick(.now)
        guard let request else { return }
        switch event {
        case .browsing where request.code == nil:
            ready = true
        case .advertised(let name) where request.code == name:
            ready = true
        case .found(let names) where request.code == nil:
            codes = NearbyRequest.collect(names)
        default: fail()
        }
    }
}
