import Foundation
import Observation

enum Feature: Int, CaseIterable, Identifiable {
    case performance, window, package, logs
    var id: Int { rawValue }
    var title: String { ["性能", "窗口", "传包", "日志"][id] }
    var icon: String { ["waveform.path.ecg", "macwindow", "shippingbox", "text.alignleft"][id] }
    var action: String { ["开始监控", "连接窗口", "发送 ZIP", "连接日志"][id] }
    var scope: String {
        ["整机性能 · 同用户的本地程序及 MCP 可读 · 30 分钟",
         "仅选定窗口 · 同用户的本地程序及 MCP 可访问 · 10 分钟",
         "仅发送所选 ZIP，校验后保存", "仅读取连接后新增的日志"][id]
    }
}

enum DeviceLogin {
    static func compact(_ raw: String) -> String {
        raw.filter { !$0.isWhitespace && $0 != "-" }.uppercased()
    }
    static func validNumber(_ value: String) -> Bool {
        value.utf8.count == 9 && value.first != "0" && value.utf8.allSatisfy { (48...57).contains($0) }
    }
    static func validPassword(_ value: String) -> Bool {
        value.count == 16 && value.allSatisfy { "ABCDEFGHJKLMNPQRSTUVWXYZ23456789".contains($0) }
    }
    static func formatted(_ value: String) -> String {
        [value.prefix(3),value.dropFirst(3).prefix(3),value.suffix(3)].joined(separator:" ")
    }
}

struct Device: Codable, Identifiable, Equatable {
    var id = UUID()
    var pairingID: String { id.uuidString.replacingOccurrences(of: "-", with: "") }
    var name = ""
    var ip = ""
    var sshProfile: String?
    var sshAnchor: String?
    var crossNetwork: Bool?
    var number: String?
    func conflicts(with other: Device) -> Bool {
        if let number, number == other.number { return true }
        // Private addresses may be reused by independent networks.
        return number == nil && other.number == nil && address(.performance) == other.address(.performance)
    }
    var sshConfigured: Bool { !(sshProfile ?? "").isEmpty }
    var ports = ["47321","47322","47323","47324"]
    func address(_ feature: Feature) -> String { "\(ip):\(ports[feature.id])" }
    var issue: String? {
        guard !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              name.count <= 40 else { return "名称应为 1 到 40 个字符" }
        if let sshProfile, !sshProfile.isEmpty {
            guard sshProfile.range(of: #"\A[A-Za-z0-9][A-Za-z0-9._-]{0,127}\z"#,options:.regularExpression) != nil else { return "请输入 SSH 配置中的 Host 别名" }
        }
        if let number, !DeviceLogin.validNumber(number) { return "设备 ID 无效" }
        let parts = ip.components(separatedBy: ".")
        let bytes = parts.compactMap(UInt8.init)
        guard bytes.count == 4, bytes.map(String.init) == parts,
              bytes[0] == 10 || bytes[0] == 127 ||
              (bytes[0] == 192 && bytes[1] == 168) ||
              (bytes[0] == 172 && (16...31).contains(bytes[1]))
        else { return "请输入私网 IPv4 地址" }
        guard ports.count == 4, Set(ports).count == 4,
              ports.allSatisfy({ if let p = UInt16($0) { return p > 0 && String(p) == $0 }; return false })
        else { return "请填写 4 个不同的端口，范围 1–65535" }
        return nil
    }
}

@Observable final class Inventory {
    var bridgeFailed = false
    private let defaults: UserDefaults
    private let key = "deviceLab.devices.v1"
    private(set) var peers: [Peer] = []
    private let browser = NearbyBrowser()
    private(set) var nearby = [NearbyHost]()
    var available: [NearbyHost] {
        nearby.filter { host in host.enrollable && !peers.contains { $0.address(.performance) == host.endpoint } }
    }
    func discover() {
        peers.forEach { $0.refreshHint() }
        browser.changed = { [weak self] hosts in self?.updateNearby(hosts) }
        browser.start()
    }
    func updateNearby(_ hosts: [NearbyHost]) {
        nearby = hosts
        for peer in peers { match(peer) }
    }
    func match(_ peer: Peer) {
        guard let hint=peer.hint, !peer.legacy, peers.contains(where:{$0 === peer}) else { return }
        // Newer announcements supersede cached records while Bonjour expires them.
        let host=nearby.last { $0.matches(hint) }
        let changed = peer.candidate != host
        peer.candidate = host
        if changed, host != nil {
            peer.link.addressChanged(peer)
        }
    }
    func enroll(_ host: NearbyHost) {
        guard available.contains(host) else {return}
        var item = Device(name:host.label,ip:host.ip)
        item.ports[0]=String(host.port)
        guard validate(item)==nil else {return}
        save(item)
        selected.link.connect(selected)
    }
    func canUse(_ host: NearbyHost, for peer: Peer) -> Bool {
        guard peers.contains(where:{$0 === peer}), let hint=peer.hint, host.matches(hint),
              !peers.contains(where:{peer.device.number == nil && $0 !== peer && $0.device.number == nil && $0.address(.performance)==host.endpoint}) else {return false}
        var next=peer.device
        next.ip=host.ip
        next.ports[0]=String(host.port)
        return next.issue==nil
    }
    fileprivate func authenticated(_ host: NearbyHost, peer: Peer) -> Bool {
        guard canUse(host,for:peer) else {return false}
        return commitAddress(host.endpoint,peer:peer)
    }
    fileprivate func commitAddress(_ endpoint: String, peer: Peer) -> Bool {
        let parts = endpoint.components(separatedBy:":")
        let adding = !peers.contains(where:{$0 === peer})
        guard parts.count == 2, peer.paired, !adding || (peer.device.number != nil && peer.device.ip.isEmpty) else { return false }
        var updated = peer.device
        updated.ip = parts[0]
        updated.ports[0] = parts[1]
        guard updated.issue == nil, !peers.contains(where:{$0 !== peer && $0.device.conflicts(with:updated)}) else { return false }
        if adding {
            peers.append(peer)
            selectedID = peer.id
        }
        if updated.sshConfigured && updated.sshAnchor == nil { updated.sshAnchor=peer.device.ip }
        peer.device=updated
        persist()
        return true
    }
    let local = Peer(Device(name: "这台 Mac", ip: "127.0.0.1"), local: true)
    var selectedID: UUID?
    var selected: Peer { peers.first { $0.id == selectedID } ?? local }
    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        if let data = defaults.data(forKey: key),
           let items = try? JSONDecoder().decode([Device].self, from: data) {
            for item in items where item.issue == nil &&
                !peers.contains(where: { $0.id == item.id || $0.device.conflicts(with:item) }) {
                let peer = Peer(item)
                peers.append(peer)
                peer.inventory=self
            }
        }
    }
    fileprivate func associate(_ number: String, with peer: Peer) {
        guard DeviceLogin.validNumber(number), peer.paired, peer.device.number == nil,
              peers.contains(where:{$0 === peer}), !peers.contains(where:{$0.device.number == number}) else { return }
        peer.device.number = number
        persist()
    }
    func validate(_ device: Device) -> String? {
        if let issue = device.issue { return issue }
        if peers.contains(where: { $0.id != device.id && $0.device.conflicts(with:device) }) { return "设备地址已存在" }
        if peers.contains(where: { $0.id == device.id && $0.busy }) { return "请先结束该设备的会话" }
        return nil
    }
    func save(_ device: Device) {
        guard validate(device) == nil else { return }
        let peer=Peer(device)
        if let i = peers.firstIndex(where: { $0.id == device.id }) {
            if peers[i].device.sshProfile != device.sshProfile {peer.device.sshAnchor=nil}
            peers[i]=peer
        } else { peers.append(peer) }
        peer.inventory=self
        peer.refreshHint()
        selectedID = device.id
        persist()
    }
    @discardableResult
    func forget(_ peer: Peer) -> Bool {
        guard !peer.busy, !peer.local else { return false }
        do {
            _ = try Runner.query(["forget-device", peer.device.pairingID])
            peer.disconnect()
            peer.resetHint()
            peer.device.crossNetwork=nil
            peer.device.number=nil
            peer.device.sshAnchor=nil
            persist()
            peer.channel.note = "已解除本机配对"
            peer.channel.error = ""
            return true
        } catch { peer.channel.error = error.localizedDescription; return false }
    }
    func remove(_ peer: Peer) {
        guard forget(peer) else { return }
        peers.removeAll { $0.id == peer.id }
        if selectedID == peer.id { selectedID = nil }
        persist()
    }
    private func persist() { defaults.set(try? JSONEncoder().encode(peers.map(\.device)), forKey: key) }
    // A transport restart never turns an expired approval into a new prompt.
    // A manual disconnect, changed endpoint or removed device cancels restoration.
    func restoreConnections() {
        let previous = defaults.dictionary(forKey: "deviceLab.resume.v1") as? [String:String] ?? [:]
        defaults.removeObject(forKey: "deviceLab.resume.v1")
        let sessions = defaults.dictionary(forKey:"deviceLab.sessions.v1") as? [String:String] ?? [:]
        defaults.removeObject(forKey:"deviceLab.sessions.v1")
        for peer in peers where previous[peer.device.pairingID] == peer.address(.performance) {
            if let saved = sessions[peer.device.pairingID] {
                guard peer.link.restore(saved) else { continue }
            }
            peer.link.restoreConnection(peer,full:sessions[peer.device.pairingID] == nil)
        }
    }
    func shutdown() {
        browser.stop()
        let previous = peers.filter { $0.link.restoringFullAccess || $0.link.checkpoint != nil }
        var sessions: [String:String] = [:]
        for p in previous { sessions[p.device.pairingID] = p.link.checkpoint }
        defaults.set(sessions, forKey:"deviceLab.sessions.v1")
        defaults.set(Dictionary(uniqueKeysWithValues: previous.map {
            ($0.device.pairingID,$0.address(.performance))
        }), forKey: "deviceLab.resume.v1")
        let active = ([local] + peers).flatMap(\.channels).filter(\.busy)
        let groups = active.compactMap { $0.runner?.group } + peers.compactMap { $0.link.runner?.group }
        peers.forEach { $0.resetHint(); $0.ssh.close(); $0.link.stop(preserve:true) }
        active.forEach { $0.stop() }
        let deadline = DispatchTime.now() + 1.5
        for group in groups { _ = group.wait(timeout: deadline) }
    }
}

@Observable final class Peer: Identifiable {
    fileprivate(set) var device: Device
    weak var inventory: Inventory?
    private(set) var hint: String?
    var candidate: NearbyHost?
    private var hintRevision = 0
    private(set) var signalOnline = false
    var discoveryStatus: String { candidate != nil ? "已发现" : signalOnline ? "跨网在线" : "未连接" }
    private func refreshPresence(_ revision: Int) {
        guard revision == hintRevision, device.crossNetwork == true, paired else { return }
        let id = device.pairingID
        DispatchQueue.global(qos:.utility).async { [weak self] in
            struct Presence: Decodable { let online: Bool; let number: UInt32? }
            let raw = try? Runner.query(["signal-info",id])
            let status = raw.flatMap { try? JSONDecoder().decode(Presence.self,from:$0) }
            DispatchQueue.main.async { [weak self] in
                guard let self, self.hintRevision == revision, self.paired else { return }
                self.signalOnline = status?.online == true
                if let number = status?.number { self.inventory?.associate(String(number),with:self) }
                DispatchQueue.main.asyncAfter(deadline:.now()+20) { [weak self] in self?.refreshPresence(revision) }
            }
        }
    }
    func resetHint() {
        hintRevision += 1
        hint=nil
        signalOnline=false
        candidate=nil
    }
    func refreshHint() {
        guard !local, paired else { return }
        hintRevision += 1
        let revision=hintRevision, id=device.pairingID
        refreshPresence(revision)
        DispatchQueue.global(qos:.utility).async { [weak self] in
            guard let bytes = try? Runner.query(["discovery-hint",id]),
                  let value = String(data:bytes,encoding:.utf8)?.trimmingCharacters(in:.newlines),
                  value.count==64 else { return }
            DispatchQueue.main.async { [weak self] in
                guard let self, self.hintRevision==revision, self.paired else {return}
                self.hint=value
                self.inventory?.match(self)
            }
        }
    }
    let local: Bool
    var id: UUID { device.id }
    var legacy = false
    var tab = Feature.performance
    let channels = Feature.allCases.map(Channel.init)
    var channel: Channel { channels[tab.id] }
    let link = Workspace()
    let ssh = SSHDesk()
    let live=LiveFeed()
    private(set) var autoRecord=true
    func setRecording(_ enabled:Bool){
        autoRecord=enabled
        let window=channels[Feature.window.id]
        if !enabled {live.pause()}
        else if window.canLock && live.runner==nil {live.play(self,edge:1280)}
    }
    var busy: Bool { link.busy || channels.contains(where: \.busy) }
    func disconnect() {
        ssh.close()
        link.stop()
        channels.forEach { $0.stop() }
    }
    func address(_ feature: Feature) -> String { device.address(legacy ? feature : .performance) }
    var active: Int { channels.filter { $0.phase == .active }.count }
    init(_ item: Device, local: Bool = false) {
        device = item; self.local = local
        channels.forEach {$0.owner=self}
    }
}

// One physical connection per paired device. Feature workers use its private
// socket and cannot select a second network endpoint. A reconnect never repeats
// an upload, command, click or capture with side effects.
@Observable final class Workspace {
    private(set) var runner: Runner?
    private(set) var token = ""
    private(set) var mode = ""
    private(set) var p2p = false
    private(set) var code = ""
    private(set) var note = ""
    private(set) var error = ""
    private var retry: DispatchWorkItem?
    private var attempts = 0
    private var waitingForMove = false
    private(set) var restoringFullAccess = false
    private var stopped = false
    private var sessionID = ""
    private var resumeUntil: Date?
    var checkpoint: String? {
        guard !stopped, !sessionID.isEmpty, (ready && mode == "审批授权") || resumeUntil != nil else { return nil }
        let deadline = resumeUntil ?? Date().addingTimeInterval(600)
        guard deadline > Date() else { return nil }
        return sessionID + "/" + String(deadline.timeIntervalSince1970) + "/" + (resumeMonitor ? "1" : "0")
    }
    func restore(_ value: String) -> Bool {
        let fields = value.split(separator:"/")
        guard fields.count == 3, fields[0].count == 24, fields[0].allSatisfy({$0.isHexDigit}),
              let stamp = Double(fields[1]), (0...600).contains(Date(timeIntervalSince1970:stamp).timeIntervalSinceNow) else { return false }
        sessionID = String(fields[0])
        resumeUntil = Date(timeIntervalSince1970:stamp)
        resumeMonitor = fields[2] == "1"
        return true
    }
    var resumeMonitor = false
    var resumeLogs=false
    var resumeWindow:String?
    private func restoreObservers(_ peer:Peer,attempt:Int=0) {
        let expected=token
        let perf=peer.channels[Feature.performance.id],logs=peer.channels[Feature.logs.id],window=peer.channels[Feature.window.id]
        let pending=[perf,logs,window].contains{$0.phase == .stopping}
        if pending && attempt<40 {
            DispatchQueue.main.asyncAfter(deadline:.now()+0.15){[weak self,weak peer] in
                guard let self, let peer,self.ready,self.token==expected else{return}
                self.restoreObservers(peer,attempt:attempt+1)
            }
            return
        }
        if resumeMonitor && !perf.busy {perf.start(peer,restoring:true)}
        if resumeLogs && !logs.busy && logs.archive==nil {logs.start(peer,restoring:true)}
        if let target=resumeWindow, !window.busy && window.accepts(target) {
            window.click=true
            window.start(peer,run:target,restoring:true)
        }
    }
    private var debugRequested = false
    private(set) var awaitingApproval = false

    func startDebugging(_ peer: Peer) {
        guard ready else {
            if !busy { connect(peer) }
            debugRequested = busy && !stopped
            return
        }
        debugRequested = false
        for feature in [Feature.performance, .window, .logs] {
            let channel = peer.channels[feature.id]
            guard !channel.busy else { continue }
            if feature == .window { channel.click = true }
            if feature == .logs { channel.archive = nil }
            channel.start(peer)
        }
    }
    var ready: Bool { !mode.isEmpty && !stopped }
    var busy: Bool { runner != nil || retry != nil || waitingForMove }

    func restoreConnection(_ peer: Peer, full: Bool) {
        restoringFullAccess = full
        connect(peer,resume:true)
    }
    func connect(_ peer: Peer, request: Feature? = nil, resume: Bool = false, skipping failed: NearbyHost? = nil, password: String? = nil) {
        let joining = password != nil
        guard !busy, !peer.legacy, !peer.local else { return }
        if let password {
            guard let number = peer.device.number, DeviceLogin.validNumber(number),
                  DeviceLogin.validPassword(password), !peer.paired, !resume, peer.device.ip.isEmpty else {
                error = "请检查设备 ID 和随机密码"
                return
            }
        } else if peer.device.issue != nil { return }
        waitingForMove = false
        if !resume {
            restoringFullAccess = false
            attempts = 0; resumeMonitor = false; resumeUntil = nil
            resumeWindow=nil;resumeLogs=false
            peer.channels[Feature.window.id].stop()
            sessionID = String(UUID().uuidString.replacingOccurrences(of:"-",with:"").prefix(24))
        } else if let deadline = resumeUntil, deadline <= Date() {
            resumeUntil = nil; note = ""; error = "调试已过期，请重新连接"; return
        }
        token = UUID().uuidString.replacingOccurrences(of: "-", with: "")
        mode = ""; code = ""; error = ""; stopped = false; p2p = false
        note = resume ? "正在重连…" : "正在连接…"
        let job = Runner()
        runner = job
        let command = (resume ? "resume" : "hub") + (peer.device.sshConfigured ? "-ssh" : "")
        var proposed: NearbyHost?
        if let host=peer.candidate, host != failed, host.endpoint != peer.address(.performance),
           peer.paired, peer.inventory?.canUse(host,for:peer)==true {
            proposed=host
        }
        var identityVerified = false
        var signalAddress: String?
        let route = proposed
        let endpoint = route?.endpoint ?? peer.address(.performance)
        let useSignal = joining || (route == nil && peer.device.crossNetwork == true && peer.paired)
        let action = joining ? "join-by-id" : (useSignal ? "signal-" : "") + command
        let destination = joining ? peer.device.number! : endpoint
        let args = ["--desktop", peer.device.pairingID, action, destination, token] + (sessionID.isEmpty ? [] : [sessionID])
        do {
            try job.start(args, password: password, line: { [weak self, weak peer] status, lines in
                guard let self, let peer, self.runner === job, status, !self.stopped else { return }
                for line in lines {
                    if line.hasPrefix("Error: ") {
                        self.error = String(line.dropFirst(7))
                    } else if line.range(of: #"^校验码  [A-F0-9]{4}(-[A-F0-9]{4}){7}$"#, options: .regularExpression) != nil {
                        guard route == nil else {
                            self.error="设备配对状态已改变，请检查设备"
                            job.stop(graceful:false)
                            return
                        }
                        self.code = String(line.dropFirst(5))
                        self.note = "首次配对"
                    } else if line == "设备身份已验证" {
                        identityVerified = true
                    } else if useSignal && line == "正在协调直连" {
                        self.note = "正在协调跨网直连…"
                    } else if useSignal && identityVerified && line == "P2P 直连" {
                        self.p2p = true
                    } else if useSignal && identityVerified && line.hasPrefix("跨网地址 ") {
                        let address = String(line.dropFirst("跨网地址 ".count))
                        if joining {
                            // The broker emits this after both sides save the verified keys.
                            guard peer.inventory?.commitAddress(address,peer:peer) == true else {
                                self.error = "无法保存已配对的设备"
                                job.stop(graceful:false)
                                return
                            }
                        } else { signalAddress = address }
                    } else if line == "等待 Windows 审批" {
                        self.awaitingApproval = true
                        self.note = "等待 Windows 允许本次调试…"
                    } else if line == "设备通道就绪 完全授权" || line == "设备通道就绪 审批授权" {
                        if let route, peer.inventory?.authenticated(route,peer:peer) != true {
                            self.error="新地址已由其他设备使用"
                            job.stop(graceful:true,endSession:true)
                            return
                        }
                        if let signalAddress, peer.inventory?.commitAddress(signalAddress,peer:peer) != true {
                            self.error="跨网地址无效或已由其他设备使用"
                            job.stop(graceful:true,endSession:true)
                            return
                        }
                        if peer.hint == nil { peer.refreshHint() }
                        self.mode = String(line.split(separator: " ").last!)
                        self.awaitingApproval = false
                        self.restoringFullAccess = self.mode == "完全授权"
                        self.resumeUntil = nil
                        self.attempts = 0
                        self.code = ""; self.note = ""; self.error = ""
                        if let request { peer.channels[request.id].start(peer) }
                        else if resume {self.restoreObservers(peer)}
                        if self.debugRequested { self.startDebugging(peer) }
                    }
                }
            }, end: { [weak self, weak peer] _ in
                guard let self, self.runner === job, let peer else { return }
                peer.ssh.close()
                let full = self.mode == "完全授权"
                let wasReady = !self.mode.isEmpty
                self.awaitingApproval = false
                let pendingDebug = self.debugRequested
                self.debugRequested = false
                self.runner = nil; self.code = ""; self.mode = ""; self.note = ""
                guard !self.stopped else { self.error = ""; return }
                if joining && !wasReady && !identityVerified {
                    if self.error.isEmpty || self.error.contains("设备连接已结束") {
                        self.error = "配对未完成，请在 Windows 刷新密码后重试"
                    }
                    return
                }
                if wasReady {
                    peer.channels.forEach { $0.stop(interrupted:true) }
                }
                let terminal = ["手动连接", "审批", "拒绝连接。", "配对", "身份已更改", "模式无效"].contains { self.error.contains($0) }
                if wasReady && !full && !self.sessionID.isEmpty {
                    self.resumeUntil = Date().addingTimeInterval(600)
                }
                // An old DHCP lease can now belong to an unrelated computer.
                // Stop trying that endpoint, but keep the original session deadline.
                let moved = self.error.contains("身份已更改")
                if terminal && !moved {
                    self.resumeUntil = nil
                    self.restoringFullAccess = false
                }
                // A Bonjour entry can outlive the network. Before authentication
                // only, try the saved address once without duplicating approval.
                if let route, !identityVerified, !wasReady, !terminal || moved {
                    self.connect(peer,request:request,resume:resume,skipping:route)
                    self.debugRequested = pendingDebug && self.busy
                    return
                }
                if !wasReady, !identityVerified, route == nil, failed == nil,
                   let host=peer.candidate, host.endpoint != endpoint,
                   peer.inventory?.canUse(host,for:peer)==true, peer.paired,
                   !terminal || moved {
                    self.connect(peer,request:request,resume:resume)
                    self.debugRequested = pendingDebug && self.busy
                    return
                }
                if moved && resume { self.waitForMove(); return }
                if (full || resume || self.resumeUntil != nil) && !terminal {
                    self.schedule(peer)
                } else if self.error.isEmpty || self.error.contains("Connection refused") || self.error.contains("timed out") || self.error.contains("No route") {
                    self.error = "无法连接，请检查 Windows 是否已开启共享和设备端口"
                }
            })
        } catch {
            runner = nil; note = ""; self.error = "启动连接失败"
        }
    }
    func waitForMove() {
        waitingForMove = true
        note = "原地址的设备已变更，正在查找已配对设备…"
        error = ""
        guard let deadline = resumeUntil else { return }
        DispatchQueue.main.asyncAfter(deadline:.now()+max(0,deadline.timeIntervalSinceNow)) { [weak self] in
            guard let self, self.waitingForMove, self.resumeUntil == deadline else { return }
            self.waitingForMove = false
            self.resumeUntil = nil
            self.note = ""
            self.error = "调试已过期，请重新连接"
        }
    }
    func addressChanged(_ peer: Peer) {
        guard retry != nil || waitingForMove, !stopped, runner == nil, !peer.legacy,
              let host=peer.candidate, peer.inventory?.canUse(host,for:peer)==true else {return}
        retry?.cancel()
        retry=nil
        waitingForMove=false
        connect(peer,resume:true)
    }
    private func schedule(_ peer: Peer) {
        let seconds = [2, 4, 8, 15, 30][min(attempts,4)]
        attempts += 1
        error = ""; note = "连接已中断，\(seconds) 秒后重连"
        let task = DispatchWorkItem { [weak self, weak peer] in
            guard let self, let peer, !self.stopped, self.retry?.isCancelled == false else { return }
            self.retry = nil
            self.connect(peer, resume: true)
        }
        retry = task
        DispatchQueue.main.asyncAfter(deadline: .now() + .seconds(seconds), execute: task)
    }
    func approve() {
        guard !code.isEmpty, let runner else { return }
        do { try runner.confirm(); code = ""; note = "等待 Windows 确认配对…" }
        catch { self.error = error.localizedDescription }
    }
    func stop(preserve: Bool = false) {
        sessionID = ""; resumeUntil = nil;resumeLogs=false;resumeWindow=nil
        debugRequested = false
        awaitingApproval = false
        waitingForMove = false
        restoringFullAccess = false
        let graceful = ready
        resumeMonitor = false; stopped = true; retry?.cancel(); retry = nil; code = ""; note = ""; mode = ""; error = ""
        runner?.stop(graceful: graceful,endSession: !preserve)
    }
}
