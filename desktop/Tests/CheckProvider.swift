import Foundation

func sampleProvider() -> ProviderScenario {
    ProviderScenario(provider: "west.example", requester: "github:reader@east.example",
                     owner: true, operatorRule: true, exposure: "0.40", maxOpen: 3, price: "0.20")
}

@MainActor
func checkProvider(_ tool: Tool) async throws {
    var plan = sampleProvider()
    func check(_ fit: Int, _ reason: ProviderReview.Reason) async throws {
        let report = try await tool.reviewProvider(plan)
        precondition(report.fit == fit && report.reason == reason && report.matches(plan))
    }
    try await check(2, .exposure)
    plan.owner = false
    try await check(0, .missingOwner)
    plan.operatorRule = false
    plan.owner = true
    try await check(0, .missingOperator)
    plan.operatorRule = true
    plan.exposure = ""
    plan.owed = "0.50"
    try await check(0, .creditUnset)
    plan.exposure = "0"
    try await check(2, .exposure)
    plan.writtenOff = "0.1"
    plan.delivered = "0.2"
    plan.exposure = "0.2"
    try await check(3, .allFit)
    plan.held = [.init(price: "0.2", maxOpen: 2, exposure: "1")]
    try await check(1, .concurrent)
    let capped = try await tool.reviewProvider(plan)
    plan.held[0].maxOpen = 1
    precondition(!capped.matches(plan))
    try await check(0, .concurrent)
    plan.held[0].maxOpen = 3
    precondition(!capped.matches(plan))
    plan.held[0].exposure = "0"
    try await check(1, .exposure)
    let input = try plan.payload()
    precondition(input.count < 8192)
    let report = try await tool.reviewProvider(plan)
    plan.attempts = 1
    precondition(!report.matches(plan))
    for bad in ["", "-0.1", "1e6", "2,5", "0", "0.20000000000000001", "NaN", "infinity"] {
        plan.price = bad
        await expect(.invalid) { _ = try plan.payload() }
    }
    plan = sampleProvider()
    plan.provider = "east.example"
    await expect(.invalid) { _ = try plan.payload() }
    plan = sampleProvider()
    plan.writtenOff = "1"
    await expect(.invalid) { _ = try plan.payload() }
    plan = sampleProvider()
    plan.held = Array(repeating: .init(price: "0.1", maxOpen: 1, exposure: "0.5"), count: 200)
    await expect(.oversized) { _ = try plan.payload() }
}
