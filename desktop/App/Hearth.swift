import AppKit
import SwiftUI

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
