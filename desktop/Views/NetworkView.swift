import SwiftUI

struct NetworkView: View {
    let session: DesktopSession
    let row: Diagnosis
    let openDraft: () -> Void
    @State private var query = ""
    @State private var onlyFree = false
    @Environment(\.colorScheme) private var appearance
    private var guild: GuildLink { session.guild }
    private var available: Color {
        appearance == .dark ? .teal : Color(red: 0.01, green: 0.41, blue: 0.42)
    }

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1)) { _ in
            let offers = guild.view?.offers() ?? []
            let current = guild.view?.stamp.upperBound(at: .now, now: .now) != nil
                && guild.view?.directory != nil
            let filtered = offers.filter { item in
                (!onlyFree || item.disclosure.free) && (query.isEmpty ||
                    item.disclosure.label.localizedCaseInsensitiveContains(query) ||
                    item.owner.member.localizedCaseInsensitiveContains(query))
            }
            Panel {
                HStack {
                    Text("Generation slots").font(.title2.bold())
                    Spacer()
                    if current {
                        Text("\(offers.filter(\.disclosure.free).count) free · \(offers.count) visible")
                            .font(.headline).foregroundStyle(available)
                    } else {
                        Text("Unavailable").foregroundStyle(.secondary)
                    }
                }
                ConnectionMap(name: session.profile.name, guild: guild, slots: filtered,
                              observed: current, available: available)
                WriterCount(link: guild, openDraft: openDraft)
                if current {
                    Text("Offers on this page. A free slot is not an assignment.")
                        .font(.caption).foregroundStyle(.secondary)
                    HStack {
                        TextField("Find a member or label", text: $query)
                            .textFieldStyle(.roundedBorder)
                        Toggle("Free only", isOn: $onlyFree)
                    }
                    ForEach(filtered) { item in
                        Divider()
                        offerRow(item)
                    }
                    if let selected = filtered.first(where: { $0.id == guild.selection }) {
                        detail(selected)
                    }
                    if let target = guild.destination {
                        HStack {
                            if guild.after != nil {
                                Button("First page") { turnPage(target, nil) }
                            }
                            Spacer()
                            if let cursor = guild.view?.directory?.next {
                                Button("Next page") { turnPage(target, cursor) }
                            }
                        }
                    }
                } else if guild.connected {
                    Text("No fresh directory. Check the pinned key, connection and clock.")
                        .foregroundStyle(.secondary)
                } else {
                    Text("Only offers shared with your member account appear here.")
                        .foregroundStyle(.secondary)
                }
            }
        }
        if guild.connected {
            RegisteredDevices(inventory: guild.view?.inventory, pinned: guild.destination?.privateControl == true)
        }
    }

    private func turnPage(_ target: Destination, _ cursor: String?) {
        guild.connect(target, tool: session.tool, seconds: row.console?.refresh_secs ?? 5, after: cursor)
    }

    private func offerRow(_ item: Advertisement) -> some View {
        Button { guild.select(item.id) } label: {
            HStack {
                Image(systemName: item.id == guild.selection ? "circle.inset.filled" : "circle")
                    .foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 4) {
                    Text(verbatim: item.disclosure.label).bold()
                    Text(verbatim: item.owner.member).font(.caption.monospaced()).foregroundStyle(.secondary)
                }
                Spacer()
                Text(verbatim: item.runner).frame(width: 60)
                Text(verbatim: item.offered).frame(width: 84)
                Text(item.disclosure.free ? "Free" : "Busy").fontWeight(.semibold)
                    .foregroundStyle(item.disclosure.free ? available : .secondary).frame(width: 70)
            }
            .padding(.vertical, 3).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityAddTraits(item.id == guild.selection ? .isSelected : [])
    }

    private func detail(_ item: Advertisement) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(verbatim: item.owner.member).font(.headline).textSelection(.enabled)
                Spacer()
                Button("Close") { guild.select(nil) }
            }
            Text(verbatim: item.disclosure.runtime).font(.caption.monospaced()).textSelection(.enabled)
            Text("Expires at \(Date(timeIntervalSince1970: Double(item.expires_ms) / 1000), style: .time)")
            WriterToggle(link: guild, offer: item)
            Text("Inspecting this offer does not reserve it or choose a writer.").foregroundStyle(.secondary)
        }.padding(14).background(.orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 10))
    }
}
