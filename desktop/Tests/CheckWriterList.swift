import Foundation

func checkWriterList() {
    func item(_ n: Int, _ seq: UInt32 = 1, owner: Int? = nil, revision: UInt32 = 1, free: Bool = true,
              start: Int64 = 1000, memory: UInt32? = 4) -> Advertisement {
        let member = owner ?? n
        return Advertisement(owner: .init(member: "github:writer\(member)@home.example",
                                           key: "member\(member)", guild: .init(domain: "home.example", key: "home")),
                             disclosure: .init(label: "Test", runtime: "runtime", memory_gib: memory, free: free),
                             slot: String(n), observed_ms: start, expires_ms: start + 5000, revision: revision, sequence: seq)
    }
    let a = item(0), b = item(1)
    var list = WriterList()
    precondition(!list.validCount(for: .named) && !list.validCount(for: .automatic))
    list.toggle(a, in: [])
    precondition(list.entries.isEmpty)
    list.toggle(a, in: [a])
    let version = list.revision
    precondition(list.validCount(for: .named) && !list.validCount(for: .guild))
    let busy = item(0, 2, free: false, start: 2000)
    list.update(previous: [a], fresh: [busy, b])
    precondition(list.entries == [busy] && list.revision == version)
    list.toggle(b, in: [busy, b])
    precondition(!list.validCount(for: .named) && list.validCount(for: .automatic))
    precondition(list.revision != version && !list.permits(item(2, owner: 1)))
    for invalid in [a, item(0, 2, free: true), item(0, 3, owner: 2), item(0, 3, revision: 2),
                    item(0, 3, start: 7000), item(0, 3, memory: nil), item(4, 3)] {
        var copy = list
        copy.update(previous: [busy, b], fresh: [invalid, b])
        precondition(copy.entries.isEmpty && copy.lost && copy.revision != list.revision)
    }
    list.update(previous: [b], fresh: [busy, b])
    precondition(list.entries.isEmpty && list.lost)
    let page = (0...32).map { item($0) }
    for row in page { list.toggle(row, in: page) }
    precondition(list.entries.count == 32 && !list.lost)
    list.toggle(page[1], in: page)
    list.toggle(page[32], in: page)
    precondition(list.entries.count == 32 && list.entries.last == page[32])
    list.update(previous: page, fresh: Array(page.dropFirst()))
    precondition(list.lost && list.entries.isEmpty)
}
