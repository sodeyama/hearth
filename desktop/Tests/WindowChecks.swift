import AppKit
import SwiftUI

@MainActor
private func launch(_ app: NSApplication) {
    let center = NotificationCenter.default
    let launched = center.addObserver(forName: NSApplication.didFinishLaunchingNotification,
                                      object: app, queue: .main) { _ in
        MainActor.assumeIsolated { endLaunchLoop() }
    }
    let timeout = Timer.scheduledTimer(withTimeInterval: 5, repeats: false) { _ in
        MainActor.assumeIsolated { endLaunchLoop() }
    }
    defer {
        timeout.invalidate()
        center.removeObserver(launched)
    }
    app.run()
}

@MainActor
private func endLaunchLoop() {
    let app = NSApplication.shared
    app.stop(nil)
    if let wake = NSEvent.otherEvent(with: .applicationDefined, location: .zero, modifierFlags: [],
                                    timestamp: 0, windowNumber: 0, context: nil, subtype: 0, data1: 0, data2: 0) {
        app.postEvent(wake, atStart: true)
    }
}

@MainActor
private func draw<V: View>(_ content: V, width: CGFloat, height: CGFloat, dark: Bool,
                           directory: URL, name: String, verify: () -> Void = {}) async throws {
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
    verify()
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
func drawMembershipDecision(_ tool: Tool, session: MembershipSession, stage: String) async throws {
    guard let path = ProcessInfo.processInfo.environment["HEARTH_TRIAL_VIEWS"] else { return }
    precondition(stage == "approve" || stage == "decline")
    NSApplication.shared.setActivationPolicy(.prohibited)
    let view = MembershipPage(tool: tool, session: session).padding(14)
    try await draw(view, width: 624, height: 708, dark: stage == "decline",
                   directory: URL(fileURLWithPath: path, isDirectory: true), name: stage)
}

@MainActor
func renderTrial(_ session: DesktopSession, stage: String) async throws {
    guard let path = ProcessInfo.processInfo.environment["HEARTH_TRIAL_VIEWS"], stage != "empty" else { return }
    let directory = URL(fileURLWithPath: path, isDirectory: true)
    let app = NSApplication.shared
    app.setActivationPolicy(.prohibited)
    if stage == "controls" {
        let owner = Owner(session: session)
        app.delegate = owner
        defer {
            owner.applicationWillTerminate(Notification(name: NSApplication.willTerminateNotification))
            app.delegate = nil
        }
        precondition(!session.ready)
        launch(app)
        let deadline = ContinuousClock.now + .seconds(12)
        while session.observedAt == nil && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(50))
        }
        precondition(session.ready && session.observedAt != nil, "Launch did not refresh the session")
        precondition(session.nearby.request == nil && session.nearby.codes.isEmpty)
        precondition(session.sharing?.intake == "off" && !session.guild.connected)
        let membership = MembershipSession()
        membership.input = try await sampleMemberInput(session.tool)
        membership.check(session.tool)
        await membership.pending?.value
        precondition(membership.review != nil && !membership.canSign)
        let request = MembershipPage(tool: session.tool, session: membership).padding(14)
        try await draw(request, width: 624, height: 752, dark: false, directory: directory, name: "membership")
        let (file, pins) = try await sampleInvitation(session.tool)
        let check = InvitationReview()
        check.input = pins
        check.review { [tool = session.tool] in try await tool.inspectInvitation(file, input: $0) }
        await check.pending?.value
        precondition(check.phase == .pending)
        let invitation = VStack(spacing: 16) {
            InvitationPanel(tool: session.tool, review: check)
        }.padding(14)
        try await draw(invitation, width: 604, height: 705, dark: false, directory: directory, name: "invitation")
        precondition(!session.guild.connected)
        try await draw(Dashboard(session: session, initial: .host), width: 940, height: 960,
                       dark: false, directory: directory, name: "host")
        let radio = TestRadio()
        radio.automatic = .browsing
        let searching = NearbySession()
        searching.start(.find, on: .wifi, using: radio)
        radio.events[0](.found(["H1-112233445566", "H1-123456789ABC", "H1-CDAB12345678"]))
        try await draw(NearbyPanel(search: searching).padding(14), width: 604, height: 464,
                       dark: true, directory: directory, name: "nearby") {
            precondition(searching.ready && searching.codes.count == 3 && searching.remaining > 0)
        }
        searching.stop()
        radio.failed = true
        let denied = NearbySession()
        denied.start(.find, on: .wifi, using: radio)
        try await draw(NearbyPanel(search: denied).padding(14), width: 604, height: 440,
                       dark: false, directory: directory, name: "denied") {
            precondition(denied.unavailable && denied.request == nil && denied.codes.isEmpty)
        }
        radio.failed = false
        session.nearby.start(.find, on: .wifi, using: radio)
        precondition(session.nearby.ready && !session.guild.connected)
        precondition(!owner.applicationShouldTerminateAfterLastWindowClosed(app))
        precondition(session.nearby.request == nil && radio.stops == 2)
        let proposal = sampleProvider()
        let limit = try await session.tool.reviewProvider(proposal)
        precondition(limit.fit == 2 && limit.reason == .exposure)
        let offer = ProviderLimits(tool: session.tool, plan: proposal, review: limit, history: true)
        try await draw(offer.padding(14), width: 604, height: 742,
                       dark: false, directory: directory, name: "limits")
        session.ask(.now)
        try await draw(StatusMenu(session: session), width: 324, height: 405, dark: true,
                       directory: directory, name: "menu")
        guard let stop = owner.session.proposed else { preconditionFailure("Missing menu confirmation") }
        await owner.session.confirm(stop)
        let saved = try await session.tool.sharing(session.profile)
        precondition(saved.emergency_lock == stop.id && saved.intake == "off" && owner.session.locked)
        try await draw(StatusMenu(session: owner.session), width: 324, height: 405, dark: false,
                       directory: directory, name: "locked")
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
        app.finishLaunching()
        if stage == "free" {
            try await renderRoster(session, directory: directory)
        }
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

@MainActor
private func renderRoster(_ session: DesktopSession, directory: URL) async throws {
    let link = session.guild
    guard let row = link.view?.offers().first, row.disclosure.free else {
        preconditionFailure("No visible writer")
    }
    link.choose(row)
    defer { link.clearWriters() }
    let catalog = try await session.tool.rolloutCatalog()
    let template = try await session.tool.rollout(sampleRollout(.named), catalog: catalog)
    let draft = try await link.memberDraft(template, tool: session.tool)
    let review = Panel {
        WriterCount(link: link, openDraft: nil)
        MemberReview(link: link, template: template, approved: draft)
    }.padding(14)
    try await draw(review, width: 626, height: 598, dark: false,
                   directory: directory, name: "roster")
    precondition(draft.current(in: link, template: template))
}
