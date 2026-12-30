import Foundation
import Observation

@MainActor
@Observable
final class DesktopSession {
    let tool: Tool
    let guild = GuildLink()
    let nearby = NearbySession()
    var rolloutForm: RolloutForm?
    private(set) var profile: Profile
    private(set) var ready = false
    private(set) var diagnosis: Diagnosis?
    private(set) var sharing: Sharing?
    private(set) var observedAt: Date?
    private(set) var refreshing = false
    private(set) var sending: Stop?
    private(set) var proposed: Stop?
    private(set) var preview: Preview?
    private var previewToken: UUID?
    var preparing: Bool { previewToken != nil }
    private(set) var saving = false
    private(set) var change: Change?

    enum Change: Equatable {
        case refused, uncertain(String), saved(UInt64)
    }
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
        guard sending == nil, !saving, next != profile else { return }
        change = nil
        invalidate()
        profile = next
        await refresh()
    }

    func invalidate() {
        rolloutForm = nil
        nearby.stop()
        guild.reset()
        epoch = UUID()
        refreshing = false
        diagnosis = nil
        sharing = nil
        observedAt = nil
        proposed = nil
        preview = nil
        previewToken = nil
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
        if let plan = preview, let report, plan.revision != report.revision || plan.intent.target != report.target {
            preview = nil
            change = .refused
        }
        diagnosis = report
        sharing = local
        observedAt = .now
        await guild.resolve(report, tool: tool)
        guard token == epoch else { return }
        refreshing = false
    }

    func ask(_ mode: Stop.Mode) {
        guard canStop, sending == nil else { return }
        if mode == .finish && (locked || unresolved?.mode == .now) { return }
        discard()
        proposed = unresolved?.mode == mode ? unresolved : Stop(profile: profile, mode: mode)
    }

    func cancelStop() { proposed = nil }

    func prepare(_ roles: Set<Role>) async {
        guard diagnosis == nil else { return }
        await previewChange { try await tool.prepare(profile, roles: roles) }
    }

    func revise(_ snapshot: Preferences, edits: [Preference: PreferenceValue]) async {
        guard profile == snapshot.profile, diagnosis?.target == snapshot.target,
              diagnosis?.revision == snapshot.revision else { change = .refused; return }
        await previewChange { try await tool.revise(snapshot, edits: edits) }
    }

    private func previewChange(_ fetch: () async throws -> Preview) async {
        guard ready, !saving, !preparing, preview == nil, proposed == nil, sending == nil else { return }
        let token = UUID()
        previewToken = token
        change = nil
        let plan = try? await fetch()
        guard token == previewToken else { return }
        previewToken = nil
        guard proposed == nil, let plan, plan.profile == profile,
              plan.revision == (diagnosis?.revision ?? 0),
              diagnosis == nil || plan.intent.target == diagnosis?.target else {
            change = .refused
            return
        }
        preview = plan
    }

    func discard() {
        preview = nil
        previewToken = nil
    }

    func save(_ plan: Preview) async {
        guard preview?.id == plan.id, profile == plan.profile, plan.expiry > .now,
              !saving, sending == nil, proposed == nil else { return }
        preview = nil
        saving = true
        do {
            let saved = try await tool.save(plan, for: profile)
            change = .saved(saved.revision)
        } catch {
            change = .uncertain(plan.id)
        }
        saving = false
        epoch = UUID()
        refreshing = false
        await refresh()
    }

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
