import Foundation
import Observation

@MainActor @Observable
final class MembershipSession {
    enum Step { case prepare, verify }
    enum Problem { case invalid, expired, unknownSave }

    var step = Step.prepare {
        didSet {
            if step != oldValue {
                application = nil
                decision = nil
                reset()
            }
        }
    }
    var input = MemberInput() { didSet { if input != oldValue { reset() } } }
    var application: URL? { didSet { reset() } }
    var decision: URL? { didSet { reset() } }
    var acknowledged = false
    var confirmation = ""
    private(set) var review: MembershipReview?
    private(set) var outcome: MemberDecision?
    private(set) var saved = false
    private(set) var problem: Problem?
    private(set) var pending: Task<Void, Never>?
    private var token = UUID()
    private var lastRead: Date?

    var ready: Bool {
        guard pending == nil, (try? input.payload(plan: step == .prepare)) != nil else { return false }
        return step == .prepare || (application != nil && decision != nil && application != decision)
    }

    var canSign: Bool {
        guard step == .prepare, let review, review.input == input, pending == nil else { return false }
        return review.accepts(confirmation, reviewed: acknowledged)
    }

    func reset() {
        token = UUID()
        pending?.cancel()
        pending = nil
        saved = false
        problem = nil
        review = nil
        outcome = nil
        lastRead = nil
        confirmation = ""
        acknowledged = false
    }

    func clear() {
        input = MemberInput()
        application = nil
        decision = nil
        reset()
    }

    func check(_ tool: Tool) {
        guard ready else { return }
        reset()
        let generation = token
        let values = input
        let files = (application, decision)
        let mode = step
        pending = Task {
            do {
                if mode == .prepare {
                    let next = try await tool.reviewMembership(values)
                    guard token == generation else { return }
                    review = next
                    lastRead = next.observed
                } else if let a = files.0, let d = files.1 {
                    let answer = try await tool.verifyMembership(values, application: a, decision: d)
                    guard token == generation else { return }
                    outcome = answer
                }
            } catch {
                guard token == generation else { return }
                problem = .invalid
            }
            pending = nil
        }
    }

    func tick(_ now: Date) {
        guard let review else { return }
        guard review.current(at: now), let lastRead, now >= lastRead else {
            reset()
            problem = .expired
            return
        }
        self.lastRead = now
    }

    func save(_ tool: Tool, reference: String, destination: URL) {
        tick(.now)
        guard canSign, let review, review.reference == reference else { return }
        let ack = acknowledged
        let value = confirmation
        reset()
        let generation = token
        pending = Task {
            do {
                try await tool.signMembership(review, confirmation: value, reviewed: ack, destination: destination)
                guard token == generation else { return }
                saved = true
            } catch {
                guard token == generation else { return }
                problem = .unknownSave
            }
            pending = nil
        }
    }
}
