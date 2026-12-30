import AppKit

@MainActor
final class Owner: NSObject, NSApplicationDelegate {
    let session: DesktopSession
    private var updates: Task<Void, Never>?

    override init() {
        session = DesktopSession()
        super.init()
    }

    init(session: DesktopSession) {
        self.session = session
        super.init()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        guard updates == nil else { return }
        NSWorkspace.shared.notificationCenter.addObserver(
            self, selector: #selector(sleeping), name: NSWorkspace.willSleepNotification, object: nil
        )
        NSWorkspace.shared.notificationCenter.addObserver(
            self, selector: #selector(woke), name: NSWorkspace.didWakeNotification, object: nil
        )
        updates = Task { [session] in
            await session.start()
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(15)) } catch { return }
                await session.refresh()
            }
        }
    }

    func applicationWillTerminate(_ notification: Notification) {
        updates?.cancel()
        updates = nil
        NSWorkspace.shared.notificationCenter.removeObserver(self)
        session.invalidate()
    }

    @objc func sleeping() {
        session.nearby.stop()
    }

    @objc private func woke() {
        session.invalidate()
        Task { await session.refresh() }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        session.nearby.stop()
        return false
    }
}
