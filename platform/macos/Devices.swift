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

struct Device: Codable, Identifiable, Equatable {
    var id = UUID()
    var pairingID: String { id.uuidString.replacingOccurrences(of: "-", with: "") }
    var name = ""
    var ip = ""
    var sshProfile: String?
    var sshConfigured: Bool { !(sshProfile ?? "").isEmpty }
    var ports = ["47321","47322","47323","47324"]
    func address(_ feature: Feature) -> String { "\(ip):\(ports[feature.id])" }
    var issue: String? {
        guard !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              name.count <= 40 else { return "名称应为 1 到 40 个字符" }
        if let sshProfile, !sshProfile.isEmpty {
            guard sshProfile.range(of: #"\A[A-Za-z0-9][A-Za-z0-9._-]{0,127}\z"#,options:.regularExpression) != nil else { return "请输入 SSH 配置中的 Host 别名" }
        }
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
    let local = Peer(Device(name: "这台 Mac", ip: "127.0.0.1"), local: true)
    var selectedID: UUID?
    var selected: Peer { peers.first { $0.id == selectedID } ?? local }
    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        if let data = defaults.data(forKey: key),
           let items = try? JSONDecoder().decode([Device].self, from: data) {
            for item in items where item.issue == nil &&
                !peers.contains(where: { $0.id == item.id || $0.device.address(.performance) == item.address(.performance) }) {
                peers.append(Peer(item))
            }
        }
    }
    func validate(_ device: Device) -> String? {
        if let issue = device.issue { return issue }
        if peers.contains(where: { $0.id != device.id && $0.device.address(.performance) == device.address(.performance) }) { return "设备地址已存在" }
        if peers.contains(where: { $0.id == device.id && $0.busy }) { return "请先结束该设备的会话" }
        return nil
    }
    func save(_ device: Device) {
        guard validate(device) == nil else { return }
        if let i = peers.firstIndex(where: { $0.id == device.id }) { peers[i] = Peer(device) }
        else { peers.append(Peer(device)) }
        selectedID = device.id
        persist()
    }
    @discardableResult
    func forget(_ peer: Peer) -> Bool {
        guard !peer.busy, !peer.local else { return false }
        do {
            _ = try Runner.query(["forget-device", peer.device.pairingID])
            peer.disconnect()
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
            peer.link.connect(peer,resume: true)
        }
    }
    func shutdown() {
        let previous = peers.filter { ($0.link.ready && $0.link.mode == "完全授权") || $0.link.checkpoint != nil }
        var sessions: [String:String] = [:]
        for p in previous { sessions[p.device.pairingID] = p.link.checkpoint }
        defaults.set(sessions, forKey:"deviceLab.sessions.v1")
        defaults.set(Dictionary(uniqueKeysWithValues: previous.map {
            ($0.device.pairingID,$0.address(.performance))
        }), forKey: "deviceLab.resume.v1")
        let active = ([local] + peers).flatMap(\.channels).filter(\.busy)
        let groups = active.compactMap { $0.runner?.group } + peers.compactMap { $0.link.runner?.group }
        peers.forEach { $0.ssh.close(); $0.link.stop(preserve:true) }
        active.forEach { $0.stop() }
        let deadline = DispatchTime.now() + 1.5
        for group in groups { _ = group.wait(timeout: deadline) }
    }
}

@Observable final class Peer: Identifiable {
    let device: Device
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
    private(set) var code = ""
    private(set) var note = ""
    private(set) var error = ""
    private var retry: DispatchWorkItem?
    private var attempts = 0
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
    var busy: Bool { runner != nil || retry != nil }

    func connect(_ peer: Peer, request: Feature? = nil, resume: Bool = false) {
        guard !busy, !peer.legacy, !peer.local, peer.device.issue == nil else { return }
        if !resume {
            attempts = 0; resumeMonitor = false; resumeUntil = nil
            resumeWindow=nil;resumeLogs=false
            peer.channels[Feature.window.id].stop()
            sessionID = String(UUID().uuidString.replacingOccurrences(of:"-",with:"").prefix(24))
        } else if let deadline = resumeUntil, deadline <= Date() {
            resumeUntil = nil; note = ""; error = "调试已过期，请重新连接"; return
        }
        token = UUID().uuidString.replacingOccurrences(of: "-", with: "")
        mode = ""; code = ""; error = ""; stopped = false
        note = resume ? "正在重连…" : "正在连接…"
        let job = Runner()
        runner = job
        let command = (resume ? "resume" : "hub") + (peer.device.sshConfigured ? "-ssh" : "")
        let args = ["--desktop", peer.device.pairingID, command, peer.address(.performance), token] + (sessionID.isEmpty ? [] : [sessionID])
        do {
            try job.start(args, line: { [weak self, weak peer] status, lines in
                guard let self, let peer, self.runner === job, status, !self.stopped else { return }
                for line in lines {
                    if line.hasPrefix("Error: ") {
                        self.error = String(line.dropFirst(7))
                    } else if line.range(of: #"^校验码  [A-F0-9]{4}(-[A-F0-9]{4}){7}$"#, options: .regularExpression) != nil {
                        self.code = String(line.dropFirst(5))
                        self.note = "首次配对"
                    } else if line == "等待 Windows 审批" {
                        self.awaitingApproval = true
                        self.note = "等待 Windows 允许本次调试…"
                    } else if line == "设备通道就绪 完全授权" || line == "设备通道就绪 审批授权" {
                        self.mode = String(line.split(separator: " ").last!)
                        self.awaitingApproval = false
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
                self.debugRequested = false
                self.runner = nil; self.code = ""; self.mode = ""; self.note = ""
                guard !self.stopped else { self.error = ""; return }
                if wasReady {
                    peer.channels.forEach { $0.stop(interrupted:true) }
                }
                let terminal = ["手动连接", "审批", "拒绝连接。", "配对", "身份已更改", "模式无效"].contains { self.error.contains($0) }
                if wasReady && !full && !self.sessionID.isEmpty {
                    self.resumeUntil = Date().addingTimeInterval(600)
                }
                if terminal { self.resumeUntil = nil }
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
        let graceful = ready
        resumeMonitor = false; stopped = true; retry?.cancel(); retry = nil; code = ""; note = ""; mode = ""; error = ""
        runner?.stop(graceful: graceful,endSession: !preserve)
    }
}
