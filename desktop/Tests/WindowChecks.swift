import AppKit
import SwiftUI

@MainActor
private func draw<V: View>(_ content: V, width: CGFloat, height: CGFloat, dark: Bool,
                           directory: URL, name: String) async throws {
    let bounds = CGRect(x: 0, y: 0, width: width, height: height)
    let view = content.environment(\.locale, Locale(identifier: "ja"))
        .frame(width: width, height: height).background(Color(nsColor: .windowBackgroundColor))
    let host = NSHostingView(rootView: view)
    let window = NSWindow(contentRect: bounds, styleMask: .borderless, backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
    window.contentView = host
    host.frame = bounds
    window.displayIfNeeded()
    host.layoutSubtreeIfNeeded()
    try await Task.sleep(for: .milliseconds(name == "host" ? 2300 : 220))
    guard let image = host.bitmapImageRepForCachingDisplay(in: bounds) else {
        preconditionFailure("Missing bitmap")
    }
    host.cacheDisplay(in: bounds, to: image)
    let png = image.representation(using: .png, properties: [:])!
    precondition(image.pixelsWide >= Int(width) && image.pixelsHigh >= Int(height) && png.count > 4000)
    try png.write(to: directory.appending(path: name + ".png"), options: .withoutOverwriting)
    window.close()
}

@MainActor
func renderTrial(_ session: DesktopSession, stage: String) async throws {
    guard let path = ProcessInfo.processInfo.environment["HEARTH_TRIAL_VIEWS"], stage != "empty" else { return }
    let directory = URL(fileURLWithPath: path, isDirectory: true)
    let app = NSApplication.shared
    app.setActivationPolicy(.prohibited)
    app.finishLaunching()
    if stage == "controls" {
        session.ask(.now)
        try await draw(StatusMenu(session: session), width: 324, height: 405, dark: true,
                       directory: directory, name: "menu")
        session.cancelStop()
        try await draw(Dashboard(session: session, initial: .host), width: 940, height: 960,
                       dark: false, directory: directory, name: "host")
        let catalog = try await session.tool.rolloutCatalog()
        let input = sampleRollout(.named)
        let review = try await session.tool.rollout(input, catalog: catalog)
        let editor = Panel {
            RolloutEditor(session: session, form: RolloutForm(catalog: catalog, initial: input))
        }.padding(14)
        try await draw(editor, width: 626, height: 662, dark: false,
                       directory: directory, name: "editor")
        let price = Panel {
            RolloutSummary(session: session, review: review)
        }.padding(14)
        try await draw(price, width: 626, height: 420, dark: true,
                       directory: directory, name: "estimate")
        await session.select(try Profile("unconfigured"))
        try await draw(Dashboard(session: session), width: 940, height: 620, dark: true,
                       directory: directory, name: "setup")
    } else {
        let page: SectionID = switch stage {
        case "submitted": .experiments
        case "ready": .results
        case "settled", "offline": .ledger
        default: .network
        }
        try await draw(Dashboard(session: session, initial: page), width: stage == "free" ? 1140 : 940,
                       height: ["owner", "free"].contains(stage) ? 1020 : 700,
                       dark: ["busy", "settled"].contains(stage), directory: directory, name: stage)
    }
}
