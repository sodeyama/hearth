import AppKit
import SwiftUI

@MainActor
final class Owner: NSObject, NSApplicationDelegate {
    let session = DesktopSession()

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSWorkspace.shared.notificationCenter.addObserver(
            self, selector: #selector(woke), name: NSWorkspace.didWakeNotification, object: nil
        )
        Task {
            await session.start()
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(15)) } catch { return }
                await session.refresh()
            }
        }
    }

    @objc private func woke() {
        session.invalidate()
        Task { await session.refresh() }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
}

@main
struct HearthDesktop: App {
    @NSApplicationDelegateAdaptor(Owner.self) private var owner

    var body: some Scene {
        Window("Hearth", id: "dashboard") {
            Dashboard(session: owner.session)
        }
        .defaultSize(width: 1150, height: 780)
        .windowResizability(.contentMinSize)

        MenuBarExtra {
            StatusMenu(session: owner.session)
        } label: {
            Label(owner.session.locked ? "Locked" : owner.session.sharing == nil ? "Hearth" : "Off",
                  systemImage: owner.session.locked ? "lock.shield" : "flame")
        }
        .menuBarExtraStyle(.window)
    }
}
