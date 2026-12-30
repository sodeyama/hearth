import Foundation
import Network

@MainActor
func checkBonjour() {
    let bundle = Bundle.main
    let services = bundle.infoDictionary?["NSBonjourServices"] as? [String]
    precondition(services == [NearbyBonjour.type])
    let purpose = bundle.object(forInfoDictionaryKey: "NSLocalNetworkUsageDescription") as? String
    precondition(purpose?.isEmpty == false)
    let code = "H1-ABCDEF012345"
    let settings = NearbyBonjour.parameters(for: .wifi)
    precondition(settings.requiredInterfaceType == .wifi && !settings.includePeerToPeer)
    let ethernet = NearbyBonjour.parameters(for: .ethernet)
    precondition(ethernet.requiredInterfaceType == .wiredEthernet && !ethernet.includePeerToPeer)
    let service = NearbyBonjour.service(code)
    precondition(service.name == code && service.type == "_hearth-invite._tcp" && service.domain == "local.")
    precondition(service.noAutoRename && (service.txtRecord?.isEmpty ?? true))
    precondition(NearbyBonjour.matches([.wifi], .wifi))
    precondition(NearbyBonjour.matches([.wiredEthernet], .ethernet))
    precondition(!NearbyBonjour.matches([], .wifi))
    precondition(!NearbyBonjour.matches([.loopback], .wifi))
    precondition(!NearbyBonjour.matches([.wifi, .wiredEthernet], .wifi))
    precondition(!NearbyBonjour.matches([.wifi], .ethernet))
    func read(_ name: String, _ type: String = "_hearth-invite._tcp", _ domain: String = "local.") -> String? {
        let endpoint = NWEndpoint.service(name: name, type: type, domain: domain, interface: nil)
        return NearbyBonjour.code(endpoint, on: .wifi)
    }
    precondition(read(code) == code && read(code, "_hearth-invite._tcp.") == code)
    precondition(read("malformed") == nil && read(code, "_other._tcp") == nil)
    precondition(read(code, "_hearth-invite._tcp", "elsewhere.example.") == nil)
    precondition(NearbyBonjour.code(.hostPort(host: "example.test", port: 443), on: .wifi) == nil)
}
