import SwiftUI

extension Advertisement {
    var runner: String {
        if disclosure.runtime.hasPrefix("hearth/mlx-lm@") { return "MLX" }
        if disclosure.runtime.hasPrefix("hearth/vllm@") { return "vLLM" }
        return "—"
    }

    var offered: String { disclosure.memory_gib.map { "\($0) GiB" } ?? "—" }
}

struct ConnectionMap: View {
    let name: String
    let guild: GuildLink
    let slots: [Advertisement]
    let observed: Bool
    let available: Color

    private var shown: [Advertisement] {
        var rows = Array(slots.prefix(4))
        if let selected = slots.first(where: { $0.id == guild.selection }),
           !rows.contains(where: { $0.id == selected.id }) {
            rows[rows.count - 1] = selected
        }
        return rows
    }

    var body: some View {
        let visible = shown
        GeometryReader { proxy in
            let width = proxy.size.width
            let height = proxy.size.height
            let profile = CGPoint(x: width * 0.16, y: height / 2)
            let broker = CGPoint(x: width * 0.47, y: height / 2)
            let positions = (0..<max(1, visible.count)).map { index in
                CGPoint(x: width - 111, y: height * (CGFloat(index) + 0.5) / CGFloat(max(1, visible.count)))
            }
            ZStack {
                Canvas { context, size in
                    var dots = Path()
                    for x in stride(from: 9.0, to: size.width, by: 18) {
                        for y in stride(from: 9.0, to: size.height, by: 18) {
                            dots.addEllipse(in: CGRect(x: x, y: y, width: 1.5, height: 1.5))
                        }
                    }
                    context.fill(dots, with: .color(.secondary.opacity(0.19)))
                    func edge(_ a: CGPoint, _ b: CGPoint, _ live: Bool) {
                        let mid = (a.x + b.x) / 2
                        var path = Path()
                        path.move(to: a)
                        path.addCurve(to: b, control1: CGPoint(x: mid, y: a.y), control2: CGPoint(x: mid, y: b.y))
                        context.stroke(path, with: .color(live ? .orange : .secondary.opacity(0.48)),
                                       style: StrokeStyle(lineWidth: live ? 2.5 : 1.5, dash: live ? [] : [4, 5]))
                    }
                    edge(profile, broker, observed)
                    for (i, point) in positions.enumerated() {
                        edge(broker, point, !visible.isEmpty && visible[i].disclosure.free)
                    }
                }.accessibilityHidden(true)
                hub(name, "desktopcomputer", .orange).position(profile)
                hub(String(localized: "Guild"), "server.rack", observed ? available : .secondary)
                    .position(broker)
                if visible.isEmpty {
                    Text(observed ? "No visible slots" : "No live directory")
                        .foregroundStyle(.secondary).frame(width: 165)
                        .padding(10).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
                        .position(positions[0])
                }
                ForEach(Array(visible.enumerated()), id: \.element.id) { i, slot in
                    let selected = slot.id == guild.selection
                    Button { guild.select(slot.id) } label: {
                        HStack(spacing: 10) {
                            Image(systemName: slot.disclosure.free ? "cpu" : "hourglass")
                                .foregroundStyle(slot.disclosure.free ? available : .secondary)
                            VStack(alignment: .leading, spacing: 3) {
                                Text(verbatim: slot.disclosure.label).font(.headline).lineLimit(1)
                                Text(verbatim: "\(slot.runner)  ·  \(slot.offered)")
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                        }.padding(10).frame(width: 174)
                            .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 11))
                            .overlay(RoundedRectangle(cornerRadius: 11)
                                .stroke(selected ? Color.orange : .secondary.opacity(0.25), lineWidth: selected ? 2 : 1))
                    }.buttonStyle(.plain).position(positions[i])
                }
            }
        }
        .frame(height: max(188, 72 * CGFloat(visible.count)))
        .background(.secondary.opacity(0.05), in: RoundedRectangle(cornerRadius: 12))
    }

    private func hub(_ text: String, _ symbol: String, _ color: Color) -> some View {
        VStack(spacing: 8) {
            Image(systemName: symbol).font(.system(size: 25, weight: .medium))
                .foregroundStyle(.white).frame(width: 62, height: 62).background(color.gradient, in: Circle())
            Text(verbatim: text).font(.headline).lineLimit(1).truncationMode(.middle)
        }.frame(width: 120)
    }
}
