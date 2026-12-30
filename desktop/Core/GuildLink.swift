import Foundation
import Observation

struct MemberView: Sendable {
    struct Stamp: Sendable {
        var wall = Date.now
        var uptime = ContinuousClock.now

        func upperBound(at date: Date, now: ContinuousClock.Instant) -> Date? {
            let interval = uptime.duration(to: now).components
            let elapsed = Double(interval.seconds) + Double(interval.attoseconds) / 1e18
            let wallElapsed = date.timeIntervalSince(wall)
            guard elapsed >= 0, wallElapsed >= 0, elapsed < 45, wallElapsed < 45,
                  abs(wallElapsed - elapsed) <= 1 else { return nil }
            return max(date, wall.addingTimeInterval(elapsed))
        }
    }

    let stamp: Stamp
    let jobs: [Experiment]?
    let credit: Balance?
    let inventory: Inventory?
    let directory: Directory?

    func offers(at date: Date = .now, now: ContinuousClock.Instant = .now) -> [Advertisement] {
        guard let bound = stamp.upperBound(at: date, now: now) else { return [] }
        let upper = (bound.timeIntervalSince1970 * 1000).rounded(.up)
        return directory?.rows.filter {
            Double($0.expires_ms) > upper && Double($0.observed_ms) <= upper
        } ?? []
    }
}

@MainActor
@Observable
final class GuildLink {
    private(set) var destination: Destination?
    private(set) var connected = false
    private(set) var loading = false
    private(set) var view: MemberView?
    private(set) var after: String?
    private(set) var selection: String?
    private(set) var roster = WriterList()
    private(set) var readFailed = false
    private var token = UUID()
    private var watcher: Task<Void, Never>?
    var transfer: Transfer?
    var downloadTask: Task<Data, Error>?
    var draftTask: Task<Data, Error>?

    func resolve(_ report: Diagnosis?, tool: Tool) async {
        if let destination, destination.matches(report) { return }
        reset()
        let key = token
        guard let report else { return }
        let endpoint = try? await tool.destination(report)
        guard key == token else { return }
        destination = endpoint
    }

    func reset() {
        disconnect()
        destination = nil
    }

    func disconnect() {
        draftTask?.cancel()
        draftTask = nil
        downloadTask?.cancel()
        downloadTask = nil
        transfer = nil
        token = UUID()
        watcher?.cancel()
        watcher = nil
        connected = false
        loading = false
        after = nil
        selection = nil
        roster = WriterList()
        view = nil
        readFailed = false
    }

    func connect(_ expected: Destination, tool: Tool, seconds: Int, after cursor: String? = nil) {
        guard expected == destination else { return }
        if let cursor, view?.directory?.next != cursor { return }
        disconnect()
        connected = true
        after = cursor
        let key = token
        watcher = Task { [weak self] in
            while !Task.isCancelled {
                guard let keep = await self?.observe(expected, key: key, tool: tool), keep else { break }
                do { try await Task.sleep(for: .seconds(min(3600, max(5, seconds)))) } catch { break }
            }
        }
    }

    func select(_ slot: String?) {
        guard let slot else { selection = nil; return }
        if view?.offers().contains(where: { $0.slot == slot }) == true { selection = slot }
    }

    func choose(_ row: Advertisement) {
        guard connected, let view else { return }
        roster.toggle(row, in: view.offers())
    }

    func clearWriters() { roster = WriterList() }

    func currentWriters() -> [Advertisement] {
        guard connected, let view else { return [] }
        return roster.current(in: view.offers()) ?? []
    }

    private func observe(_ target: Destination, key: UUID, tool: Tool) async -> Bool {
        guard key == token else { return false }
        loading = true
        defer { if key == token { loading = false } }
        do {
            let current = try await tool.inspect(target.profile)
            guard target.matches(current), try await tool.destination(current) == target else {
                throw ToolError.superseded
            }
            guard key == token else { return false }
            let stamp = MemberView.Stamp()
            let cursor = after
            async let jobs = try? tool.experiments(target)
            async let credit = try? tool.balance(target)
            async let offers = try? tool.directory(target, after: cursor)
            let directory = await offers
            let inventory = try? await tool.devices(target)
            let latest = await MemberView(stamp: stamp, jobs: jobs, credit: credit,
                                          inventory: inventory, directory: directory)
            guard key == token else { return false }
            guard target.matches(try await tool.inspect(target.profile)) else { throw ToolError.superseded }
            guard key == token else { return false }
            let earlier = view?.offers() ?? []
            let fresh = latest.offers()
            if let old = earlier.first(where: { $0.id == selection }),
               fresh.contains(where: { $0.continues(old) }) {
                selection = old.slot
            } else {
                selection = nil
            }
            roster.update(previous: earlier, fresh: fresh)
            view = latest
            readFailed = latest.jobs == nil && latest.credit == nil &&
                latest.directory == nil && latest.inventory == nil
            return true
        } catch {
            if key == token { reset() }
            return false
        }
    }
}
