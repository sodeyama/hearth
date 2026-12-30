import Darwin
import Foundation

struct MemberDraft: Sendable {
    struct Receipt: Decodable {
        struct Selection: Decodable {
            struct Terms: Decodable {
                let mode: Rollout.Mode
                let writers: [Advertisement.Owner]
                let score_guilds: [Advertisement.Owner.Guild]
            }
            struct Review: Decodable {
                let requester: Advertisement.Owner
                let job, manifest_sha256: String
            }
            let assignment: Terms
            let review: Review
            let quote: Cost
        }
        let state, reference: String
        let submitted, reserved, live_eligibility_checked: Bool
        let draft: Selection

        func checked(template: RolloutReview, pins: [Advertisement.Owner], member: String) -> Bool {
            let id = template.request.author + "@" + template.request.guild
            let choice = draft.assignment
            let cost = draft.quote
            return state == "unsigned" && !submitted && !reserved && !live_eligibility_checked
                && reference.wholeMatch(of: /[a-f0-9]{64}/) != nil
                && draft.review.job.wholeMatch(of: /[a-f0-9]{32}/) != nil
                && draft.review.requester.member == member && member.lowercased() == id.lowercased()
                && draft.review.requester.guild.domain == template.request.guild
                && template.request.mode != .guild && choice.mode == template.request.mode
                && choice.writers == pins && choice.score_guilds.isEmpty
                && cost.valid && cost.shards == template.cost.shards
                && cost.writing_ncu == template.cost.writing_ncu && cost.audit_ncu == template.cost.audit_ncu
                && cost.estimated_ncu == template.cost.estimated_ncu
        }
    }

    let file: DraftFile
    let receipt: Receipt
    let target: Destination
    let rosterRevision: UUID
    let templateDigest: String

    @MainActor
    func current(in link: GuildLink, template: RolloutReview) -> Bool {
        let writers = link.currentWriters().map(\.owner)
        return target == link.destination && link.roster.revision == rosterRevision
            && templateDigest == template.file.digest && !writers.isEmpty
            && link.view?.inventory?.owner == receipt.draft.review.requester.member
            && receipt.draft.assignment.writers == writers
    }
}

extension GuildLink {
    func memberDraft(_ template: RolloutReview, tool: Tool) async throws -> MemberDraft {
        let rows = currentWriters()
        let pick = roster.revision
        guard let target = destination, target.privateControl, draftTask == nil, !rows.isEmpty,
              roster.validCount(for: template.request.mode), template.reply.state == "template",
              let member = view?.inventory?.owner,
              member.lowercased() == (template.request.author + "@" + template.request.guild).lowercased()
        else { throw ToolError.unavailable }

        let folder = FileManager.default.temporaryDirectory.appending(path: "hearth-\(UUID().uuidString)")
        guard mkdir(folder.path, 0o700) == 0 else { throw ToolError.unavailable }
        let source = folder.appending(path: "template.toml")
        let output = folder.appending(path: "members.toml")
        defer {
            unlink(source.path)
            unlink(output.path)
            rmdir(folder.path)
        }
        try template.file.save(to: source)
        try await checkRoster(target, pick, tool: tool)
        guard draftTask == nil else { throw ToolError.unavailable }
        var args = ["network", "--profile", target.profile.name, "draft", "--template", source.path,
                    "--out", output.path, "--json"]
        for row in rows { args += ["--slot", row.slot] }
        let work = Task { try await tool.output(args, timeout: .seconds(30)) }
        draftTask = work
        defer { if draftTask == work { draftTask = nil } }
        let data = try await withTaskCancellationHandler {
            try await work.value
        } onCancel: { work.cancel() }
        let reply: MemberDraft.Receipt = try Tool.parseMember(data)
        guard reply.checked(template: template, pins: rows.map(\.owner), member: member) else {
            throw ToolError.invalid
        }
        let file = try DraftFile(output, expected: reply.draft.review.manifest_sha256)
        guard file.data.starts(with: template.file.data), file.data.count > template.file.data.count else {
            throw ToolError.invalid
        }
        try await checkRoster(target, pick, tool: tool)
        let result = MemberDraft(file: file, receipt: reply, target: target, rosterRevision: pick,
                                 templateDigest: template.file.digest)
        guard result.current(in: self, template: template) else { throw ToolError.superseded }
        return result
    }

    private func checkRoster(_ target: Destination, _ pick: UUID, tool: Tool) async throws {
        let report = try await tool.inspect(target.profile)
        guard target.matches(report), try await tool.destination(report) == target,
              destination == target, roster.revision == pick, !currentWriters().isEmpty else {
            throw ToolError.superseded
        }
        try Task.checkCancellation()
    }
}
