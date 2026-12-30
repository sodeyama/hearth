import Foundation

@MainActor
func expect(_ error: ToolError, _ action: @MainActor () async throws -> Void) async {
    do {
        try await action()
        preconditionFailure("Operation unexpectedly succeeded")
    } catch let actual as ToolError {
        precondition(error == actual, "Unexpected tool error")
    } catch { preconditionFailure("Unexpected failure") }
}

@main
struct DesktopTests {
    @MainActor
    static func main() async throws {
        let args = CommandLine.arguments
        let home = URL(fileURLWithPath: args[2], isDirectory: true)
        let tool = Tool(executable: URL(fileURLWithPath: args[1]), home: home)
        if args.count == 4, args[3] == "controls" {
            let session = DesktopSession(tool: tool, profile: try Profile("studio"))
            try await renderTrial(session, stage: "controls")
            return
        }
        try await tool.checkVersion()
        if args.count == 5, args[3] == "membership" {
            try await membershipTrial(tool, stage: args[4])
            return
        }
        if args.count == 4 {
            try await checkAuthorizedRead(tool, args[3])
            return
        }
        for name in ["", ".", "-h", "with space", "a/b", "x\ny", String(repeating: "a", count: 65)] {
            await expect(.profile) { _ = try Profile(name) }
        }
        _ = try Profile("desk_1.2-3")
        _ = try Profile(String(repeating: "x", count: 64))
        await expect(.unavailable) {
            try await Tool(executable: home.appending(path: "missing"), home: home).checkVersion()
        }
        await expect(.refused) { _ = try await tool.output(["--invalid"]) }
        await expect(.invalid) { let _: String = try await tool.call(["-h"]) }
        await expect(.oversized) { _ = try await tool.output(["-h", "--json"], limit: 128) }
        await expect(.oversized) { _ = try await tool.output([], input: Data(count: 8193)) }
        await expect(.deadline) { _ = try await tool.output(["-h", "--json"], timeout: .zero) }
        try await checkLocal(tool)
        try await checkSession(tool)
        try await checkPreparation(tool)
        try await checkPreview(tool)
        try await checkLimits(tool)
        try await checkSignals(tool)
        try await checkMember(tool)
        try await checkExpiry(tool)
        try await checkInvitation(tool)
        try await checkMembership(tool)
        try await checkMembershipSession(tool)
        try await checkNearby(tool)
        try await checkProvider(tool)
        try await checkManifest(tool)
        try await checkRollout(tool)
        checkWriterList()
        print("Desktop checks passed")
    }
}
