import SwiftUI

struct GuildBar: View {
    let session: DesktopSession
    let row: Diagnosis
    private var guild: GuildLink { session.guild }

    var body: some View {
        HStack(spacing: 14) {
            Image(systemName: "network").font(.title2).foregroundStyle(.secondary)
            VStack(alignment: .leading, spacing: 4) {
                if let target = guild.destination {
                    Text(verbatim: target.address).font(.body.monospaced()).textSelection(.enabled)
                    if guild.readFailed {
                        Label("No current reply. Retrying…", systemImage: "wifi.exclamationmark")
                    } else if let view = guild.view {
                        TimelineView(.periodic(from: .now, by: 1)) { _ in
                            if view.stamp.upperBound(at: .now, now: .now) == nil {
                                Label("Last observation is stale.", systemImage: "clock.badge.exclamationmark")
                            } else {
                                Text("Last read at \(view.stamp.wall, style: .time)").foregroundStyle(.secondary)
                            }
                        }
                    } else if guild.connected {
                        Text("Contacting the Guild…").foregroundStyle(.secondary)
                    } else {
                        Text("Read member records until disconnected.").foregroundStyle(.secondary)
                    }
                } else if row.console == nil {
                    Text("Select a profile with the console role.").font(.headline)
                } else {
                    Text("Connect a registered member").font(.headline)
                    Text("This console needs a saved identity and a supported broker address.")
                        .foregroundStyle(.secondary)
                }
            }.fixedSize(horizontal: false, vertical: true)
            Spacer()
            if let target = guild.destination {
                if guild.loading { ProgressView().controlSize(.small) }
                if guild.connected {
                    Button("Disconnect") { guild.disconnect() }
                } else {
                    Button("Connect") {
                        guild.connect(target, tool: session.tool, seconds: row.console?.refresh_secs ?? 5)
                    }.buttonStyle(.borderedProminent)
                }
            }
        }
        .padding(16)
        .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(.secondary.opacity(0.2)))
    }
}

struct RegisteredDevices: View {
    let inventory: Inventory?
    let pinned: Bool

    var body: some View {
        Panel {
            Label("My registered devices", systemImage: "laptopcomputer.and.iphone").font(.title3.bold())
            if let inventory {
                Text(verbatim: inventory.owner).font(.body.monospaced()).textSelection(.enabled)
                if inventory.devices.isEmpty {
                    Text("No devices registered to this member.")
                }
                ForEach(inventory.devices) { device in
                    Divider()
                    HStack {
                        Image(systemName: "desktopcomputer")
                        VStack(alignment: .leading) {
                            Text(verbatim: device.local_name ?? String(device.id.prefix(8))).bold()
                            if let last = device.last_seen {
                                Text("Last seen \(Date(timeIntervalSince1970: Double(last)), style: .relative) ago")
                                    .foregroundStyle(.secondary)
                            }
                        }
                        Spacer()
                        if device.closed_through < device.stop_revision { Text("Stop pending") }
                        Text(presence(device.presence)).font(.callout.bold())
                    }
                }
                Text("Status at last read. A registration grants control only and contributes no available slots.")
                    .font(.caption).foregroundStyle(.secondary)
            } else {
                Text(pinned ? "No device observation." : "Register the broker key to read private devices.")
                    .foregroundStyle(.secondary)
            }
        }
    }

    private func presence(_ state: Inventory.Device.Presence) -> LocalizedStringKey {
        switch state {
        case .connected: "Connected"
        case .stale: "Stale"
        case .never_seen: "Never seen"
        case .revoked: "Revoked"
        }
    }
}
