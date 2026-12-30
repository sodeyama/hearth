import Foundation

struct WriterList: Sendable {
    private(set) var revision = UUID()
    private(set) var entries: [Advertisement] = []
    private(set) var lost = false

    func current(in offers: [Advertisement]) -> [Advertisement]? {
        var fresh: [Advertisement] = []
        for entry in entries {
            guard let item = offers.first(where: { $0.continues(entry) }) else { return nil }
            fresh.append(item)
        }
        return fresh
    }

    mutating func update(previous: [Advertisement], fresh: [Advertisement]) {
        guard !entries.isEmpty else { return }
        guard current(in: previous) != nil, let updates = current(in: fresh) else {
            self = WriterList()
            lost = true
            return
        }
        entries = updates
    }

    func permits(_ entry: Advertisement) -> Bool {
        guard entries.count < 32 else { return false }
        func handle(_ row: Advertisement) -> String {
            String(row.owner.member.prefix { $0 != "@" }).lowercased()
        }
        return !entries.contains { old in
            old.slot == entry.slot || old.owner.key == entry.owner.key || handle(old) == handle(entry)
        }
    }

    mutating func toggle(_ row: Advertisement, in offers: [Advertisement]) {
        guard let valid = current(in: offers) else {
            self = WriterList()
            lost = true
            return
        }
        guard offers.contains(row) else { return }
        entries = valid
        if let index = entries.firstIndex(where: { $0.id == row.id }) {
            entries.remove(at: index)
        } else if permits(row) {
            entries.append(row)
        } else { return }
        revision = UUID()
        lost = false
    }

    func validCount(for mode: Rollout.Mode) -> Bool {
        switch mode {
        case .guild: false
        case .named: entries.count == 1
        case .automatic: (1...32).contains(entries.count)
        }
    }
}
