import Foundation
import Network

struct NearbyBonjour: NearbyTransport {
    nonisolated static let type = "_hearth-invite._tcp"
    nonisolated static let domain = "local."

    nonisolated static func parameters(for medium: NearbyRequest.Medium) -> NWParameters {
        let parameters = NWParameters.tcp
        parameters.includePeerToPeer = false
        parameters.requiredInterfaceType = medium == .wifi ? .wifi : .wiredEthernet
        return parameters
    }

    nonisolated static func service(_ name: String) -> NWListener.Service {
        var record = NWListener.Service(name: name, type: type, domain: domain)
        record.noAutoRename = true
        return record
    }

    nonisolated static func code(_ endpoint: NWEndpoint,
                                 on medium: NearbyRequest.Medium) -> String? {
        let expected: NWInterface.InterfaceType = medium == .wifi ? .wifi : .wiredEthernet
        guard case let .service(name, kind, zone, interface) = endpoint,
              interface == nil || interface?.type == expected,
              (kind == type || kind == type + "."), zone == domain,
              NearbyRequest.valid(name) else { return nil }
        return name
    }

    nonisolated static func matches(_ types: [NWInterface.InterfaceType],
                                    _ medium: NearbyRequest.Medium) -> Bool {
        let expected: NWInterface.InterfaceType = medium == .wifi ? .wifi : .wiredEthernet
        return !types.isEmpty && types.allSatisfy { $0 == expected }
    }

    func start(_ request: NearbyRequest, until deadline: ContinuousClock.Instant,
               emit: @escaping @MainActor @Sendable (NearbyEvent) -> Void) throws -> @MainActor () -> Void {
        let queue = DispatchQueue(label: "org.hearth-compute.nearby", qos: .utility)
        let send: @Sendable (NearbyEvent) -> Void = { event in
            DispatchQueue.main.async { emit(event) }
        }
        let parameters = Self.parameters(for: request.medium)
        let cancel: @Sendable () -> Void
        if let code = request.code {
            let listener = try NWListener(using: parameters, on: .any)
            listener.service = Self.service(code)
            listener.newConnectionHandler = { $0.cancel() }
            listener.stateUpdateHandler = { [weak listener] state in
                switch state {
                case .setup, .ready: break
                case .cancelled: send(.unavailable)
                default:
                    listener?.cancel()
                    send(.unavailable)
                }
            }
            listener.serviceRegistrationUpdateHandler = { [weak listener] change in
                guard case let .add(endpoint) = change,
                      Self.code(endpoint, on: request.medium) == code else {
                    listener?.cancel()
                    send(.unavailable)
                    return
                }
                send(.advertised(code))
            }
            cancel = { listener.cancel() }
            listener.start(queue: queue)
        } else {
            let browser = NWBrowser(for: .bonjour(type: Self.type, domain: Self.domain), using: parameters)
            browser.stateUpdateHandler = { [weak browser] state in
                switch state {
                case .setup: break
                case .ready: send(.browsing)
                case .cancelled: send(.unavailable)
                default:
                    browser?.cancel()
                    send(.unavailable)
                }
            }
            browser.browseResultsChangedHandler = { results, _ in
                let codes = results.lazy.compactMap { item -> String? in
                    guard Self.matches(item.interfaces.map(\.type), request.medium) else { return nil }
                    return Self.code(item.endpoint, on: request.medium)
                }
                send(.found(NearbyRequest.collect(codes)))
            }
            cancel = { browser.cancel() }
            browser.start(queue: queue)
        }
        let timeout = Task.detached(priority: .utility) {
            do { try await ContinuousClock().sleep(until: deadline) } catch { return }
            cancel()
        }
        return {
            timeout.cancel()
            cancel()
        }
    }
}
