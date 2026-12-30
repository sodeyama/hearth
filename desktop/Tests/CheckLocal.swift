import Foundation

@MainActor
func addWorker(_ tool: Tool, name: String) async throws -> Profile {
    let profile = try Profile(name)
    let bytes = try await tool.output(["setup", "plan", "--profile", name, "--role", "worker,console",
                                       "--if-revision", "0", "--json"])
    let plan = try JSONSerialization.jsonObject(with: bytes) as! [String: Any]
    let input = try JSONSerialization.data(withJSONObject: plan["data"]!)
    _ = try await tool.output(["setup", "apply", "--profile", name, "--plan", "-", "--json"], input: input)
    return profile
}

@MainActor
func checkLocal(_ tool: Tool) async throws {
    await expect(.refused) { _ = try await tool.inspect(Profile("unknown")) }
    let a = try await addWorker(tool, name: "desk")
    let b = try await addWorker(tool, name: "studio")
    let report = try await tool.inspect(a)
    precondition(report.roles == [.worker, .console] && report.revision == 1)
    precondition(report.worker?.blocked_by?.contains("sharing_off") == true)
    precondition(report.worker?.managed_execution?.shutdown_bound_ms == nil)
    let state = try await tool.sharing(a)
    precondition(state.intake == "off" && state.stop == nil && state.emergency_lock == nil)

    let finish = Stop(profile: a, mode: .finish)
    let stopped = try await tool.stop(finish)
    precondition(stopped.emergency_lock == nil && stopped.stop?.state == "intake_closed")
    precondition(stopped.stop?.exited == false && stopped.barrier == state.barrier + 1)
    await expect(.profile) { _ = try await tool.sharing(b, request: finish) }
    let now = Stop(profile: a, mode: .now)
    let lock = try await tool.stop(now)
    precondition(lock.emergency_lock == now.id && lock.stop?.exited == false)
    let replay = try await tool.stop(now)
    precondition(replay.barrier == lock.barrier)
    let prior = try await tool.sharing(a, request: finish)
    precondition(prior.stop?.id == finish.id && prior.emergency_lock == now.id)
    let other = try await tool.sharing(b)
    precondition(other.stop == nil && other.emergency_lock == nil)
    await expect(.invalid) { try prior.validate(a, for: now) }
    await expect(.invalid) { try prior.validate(b, for: nil) }
    precondition(!Sharing.Decision(id: now.id, mode: "now", state: "exit_confirmed", barrier: 1,
                                   check_reaped: nil, active_check: "check").exited)
    precondition(Sharing.Decision(id: now.id, mode: "now", state: "exit_confirmed", barrier: 1,
                                  check_reaped: true, active_check: "check").exited)
}
