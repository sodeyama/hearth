import Foundation
import Observation

@MainActor
@Observable
final class DesktopSession {
    let tool: Tool
    private(set) var profile: Profile
    private(set) var ready = false
    private(set) var diagnosis: Diagnosis?
    private(set) var sharing: Sharing?
    private(set) var observedAt: Date?
    private(set) var refreshing = false
    private(set) var sending: Stop?
    private(set) var proposed: Stop?
    private var uncertain: [Profile: Stop] = [:]
    private var epoch = UUID()

    init(tool: Tool = .bundled, profile: Profile = try! Profile("desk")) {
        self.tool = tool
        self.profile = profile
    }

    var unresolved: Stop? { uncertain[profile] }
    var locked: Bool { sharing?.emergency_lock != nil }
    var canStop: Bool { ready && (diagnosis == nil || diagnosis?.worker != nil) }

    func start() async {
        guard !ready else { return }
        do { try await tool.checkVersion() } catch { return }
        ready = true
        await refresh()
    }

    func select(_ next: Profile) async {
        guard sending == nil, next != profile else { return }
        invalidate()
        profile = next
        await refresh()
    }

    func invalidate() {
        epoch = UUID()
        refreshing = false
        diagnosis = nil
        sharing = nil
        observedAt = nil
        proposed = nil
    }

    func refresh() async {
        guard ready, !refreshing, sending == nil else { return }
        let token = epoch
        let selected = profile
        refreshing = true
        let report = try? await tool.inspect(selected)
        guard token == epoch else { return }
        var local: Sharing?
        if report == nil || report?.worker != nil {
            local = try? await tool.sharing(selected)
            guard token == epoch else { return }
            if let pending = unresolved, local?.stop?.id == pending.id,
               local?.stop?.mode == pending.mode.rawValue {
                uncertain.removeValue(forKey: selected)
            }
        }
        diagnosis = report
        sharing = local
        observedAt = .now
        refreshing = false
    }

    func ask(_ mode: Stop.Mode) {
        guard canStop, sending == nil else { return }
        if mode == .finish && (locked || unresolved?.mode == .now) { return }
        proposed = unresolved?.mode == mode ? unresolved : Stop(profile: profile, mode: mode)
    }

    func cancelStop() { proposed = nil }

    func confirm(_ request: Stop) async {
        guard canStop, request == proposed, request.profile == profile, sending == nil else { return }
        proposed = nil
        guard request.mode == .now || !locked else { return }
        epoch = UUID()
        refreshing = false
        sending = request
        uncertain[profile] = request
        let response = try? await tool.stop(request)
        if let response {
            uncertain.removeValue(forKey: profile)
            sharing = response
        }
        sending = nil
        await refresh()
    }
}
