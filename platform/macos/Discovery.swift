import Foundation
import CryptoKit
import Darwin

// Ask the kernel which source address it would use. A UDP connect selects
// a route without sending any data or attempting to pair with the target.
enum ManualRoute {
    static func sourceIPv4(for ip: String) -> String? {
        guard Device(name:"Windows", ip:ip).issue == nil else { return nil }
        var remote = sockaddr_in()
        remote.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        remote.sin_family = sa_family_t(AF_INET)
        remote.sin_port = UInt16(47321).bigEndian
        guard inet_pton(AF_INET, ip, &remote.sin_addr) == 1 else { return nil }
        let fd = socket(AF_INET, SOCK_DGRAM, 0)
        guard fd >= 0 else { return nil }
        defer { Darwin.close(fd) }
        let connected = withUnsafePointer(to: &remote) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard connected == 0 else { return nil }
        var local = sockaddr_in()
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        let result = withUnsafeMutablePointer(to: &local) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                getsockname(fd, $0, &length)
            }
        }
        guard result == 0, local.sin_family == AF_INET else { return nil }
        return withUnsafeBytes(of:local.sin_addr.s_addr) { $0.map(String.init).joined(separator:".") }
    }

    static func crossSubnetSource(for ip: String) -> String? {
        guard !ip.hasPrefix("127."), Device(name:"Windows", ip:ip).issue == nil,
              !NearbyBrowser.onLink(inet_addr(ip)), let source = sourceIPv4(for:ip),
              source != ip, !source.hasPrefix("127."), Device(name:"Mac", ip:source).issue == nil else { return nil }
        return source
    }
}

// A Bonjour result is a routing hint, never an authorization grant.
struct NearbyHost: Identifiable, Equatable {
    let id: String
    let ip: String
    let port: Int
    let tag: String
    var endpoint: String { "\(ip):\(port)" }
    var label: String { "Windows · " + id.prefix(6).uppercased() }
    var enrollable: Bool { tag == "new" }

    func matches(_ hint: String) -> Bool {
        guard !enrollable, hint.count == 64 else { return false }
        let message = Data("\(hint)/\(id)/\(endpoint)".utf8)
        return SHA256.hash(data: message).map { String(format: "%02x",$0) }.joined() == tag
    }

    init?(id: String, ip: String, port: Int, tag: String) {
        guard id.range(of: "^[a-f0-9]{24}$",options:.regularExpression) != nil,
              tag == "new" || tag.range(of:"^[a-f0-9]{64}$", options:.regularExpression) != nil,
              (1...65535).contains(port),
              Device(name:"Windows",ip:ip).issue == nil else { return nil }
        self.id=id; self.ip=ip; self.port=port; self.tag=tag
    }
}

// DNS-SD is restricted to the local domain. Never follow arbitrary hostnames,
// remote routes, loopback, or an address supplied by a TXT property.
final class NearbyBrowser: NSObject, NetServiceBrowserDelegate, NetServiceDelegate {
    private let browser = NetServiceBrowser()
    private var services = [String: NetService]()
    private var hosts = [NearbyHost]()
    var changed: (([NearbyHost]) -> Void)?

    func start() {
        browser.delegate = self
        browser.searchForServices(ofType:"_omnihand._tcp.",inDomain:"local.")
    }
    func stop() {
        changed = nil
        browser.delegate = nil
        browser.stop()
        for service in services.values { service.delegate = nil; service.stop() }
        services.removeAll()
        hosts.removeAll()
    }
    func netServiceBrowser(_ browser: NetServiceBrowser, didFind service: NetService, moreComing: Bool) {
        guard services.count < 64, services[service.name] == nil,
            service.name.range(of:"^[a-f0-9]{24}$",options:.regularExpression) != nil else { return }
        services[service.name] = service
        service.delegate=self
        service.resolve(withTimeout: 5)
    }
    func netServiceBrowser(_ browser: NetServiceBrowser, didRemove service: NetService, moreComing: Bool) {
        let old = services.removeValue(forKey: service.name)
        old?.delegate = nil
        old?.stop()
        hosts.removeAll { $0.id == service.name }
        changed?(hosts)
    }
    func netServiceDidResolveAddress(_ sender: NetService) {
        guard services[sender.name] === sender,
            let data = sender.txtRecordData(), data.count < 512,
            let raw = NetService.dictionary(fromTXTRecord:data)["tag"],
            let tag = String(data:raw,encoding:.utf8) else { return }
        for data in sender.addresses ?? [] where data.count >= MemoryLayout<sockaddr_in>.size {
            let addr = data.withUnsafeBytes { $0.loadUnaligned(as:sockaddr_in.self) }
            guard addr.sin_family == AF_INET, Self.onLink(addr.sin_addr.s_addr) else { continue }
            let ip = withUnsafeBytes(of:addr.sin_addr.s_addr) { $0.map(String.init).joined(separator:".") }
            guard !ip.hasPrefix("127."), let host=NearbyHost(id:sender.name,ip:ip,port:sender.port,tag:tag) else { continue }
            hosts.removeAll { $0.id == host.id }
            hosts.append(host)
            changed?(hosts)
            return
        }
    }
    static func onLink(_ target: in_addr_t) -> Bool {
        var head: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&head) == 0, let first=head else { return false }
        defer { freeifaddrs(first) }
        var local = false
        var item = head
        while let current=item {
            let row=current.pointee
            item=row.ifa_next
            guard let addr=row.ifa_addr, let mask=row.ifa_netmask,
                  addr.pointee.sa_family == AF_INET,
                  row.ifa_flags & UInt32(IFF_UP | IFF_LOOPBACK | IFF_POINTOPOINT) == UInt32(IFF_UP) else { continue }
            let ip = UnsafeRawPointer(addr).load(as:sockaddr_in.self).sin_addr.s_addr
            let net = UnsafeRawPointer(mask).load(as:sockaddr_in.self).sin_addr.s_addr
            if ip == target { return false }
            if net != 0 && (ip & net) == (target & net) && target & ~net != ~net && target & ~net != 0 { local = true }
        }
        return local
    }
}
