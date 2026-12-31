import Foundation
import Observation

struct Snapshot: Decodable, Identifiable {
    struct Info: Decodable { let os, arch: String; let logicalCpus: Int }
    struct GPU: Decodable { let model: String; let usagePercent: Double?; let dedicatedBytes: Int64? }
    struct Sample: Decodable {
        let cpuPercent: Double?
        let usedBytes, totalBytes: Int64
        let gpus: [GPU]
        let dedicatedUsedBytes:Int64?
        var memory: Double { 100 * Double(usedBytes) / max(Double(totalBytes), 1) }
    }
    let current: Sample
    let device: Info
    let sessionId: String?
    var id = Date()
    enum CodingKeys: String, CodingKey { case current, device, sessionId }
}

struct Shot {
    struct Frame: Decodable {
        let frame: String
        let width, height: Int
        var visualState: String? = nil
        var native: Bool? = nil
        var hint: String? {
            switch visualState {
            case "sparse": return "画面较空"
            case "partial": return "主体可能仍在加载"
            default: return nil
            }
        }
    }
    let meta: Frame
    let data: Data
    let time = ProcessInfo.processInfo.systemUptime
    static func capture(_ id: String, native: Bool = false) throws -> Self {
        let manager = FileManager.default
        let folder = manager.temporaryDirectory.appendingPathComponent("device-lab-\(UUID())")
        try manager.createDirectory(at: folder, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? manager.removeItem(at: folder) }
        let url = folder.appendingPathComponent("window.png")
        let bytes = try Runner.query(["capture",id,url.path] + (native ? ["--native"] : []))
        return try Self(meta: JSONDecoder().decode(Frame.self, from: bytes), data: Data(contentsOf: url))
    }
    func pixel(_ p: CGPoint, in size: CGSize) -> CGPoint? {
        let w = CGFloat(meta.width), h = CGFloat(meta.height)
        let ratio = min(size.width/w, size.height/h)
        guard ratio > 0 else { return nil }
        let x = floor((p.x - (size.width-w*ratio)/2)/ratio)
        let y = floor((p.y - (size.height-h*ratio)/2)/ratio)
        guard x >= 0, x < w, y >= 0, y < h else { return nil }
        return CGPoint(x: x, y: y)
    }
}

enum Phase { case idle, opening, pairing, waiting, active, stopping }
@Observable final class Channel {
    let feature: Feature
    private(set) var runner: Runner?
    private(set) var phase = Phase.idle
    var busy: Bool { runner != nil }
    private(set) var code = ""
    var note = ""
    var error = ""
    var session = ""
    private(set) var runID: String?
    weak var owner: Peer?
    private var lockedID:String?
    var locked:Bool {lockedID != nil}
    var desktopControl: Bool { runID == "desktop-control" }
    var desktop: Bool { desktopControl || runID == "desktop" }
    var canLock:Bool {feature == .window && phase == .active && runID != nil && !desktop}
    var selectedWindow: (id:String, title:String)?
    func accepts(_ target:String?) -> Bool {lockedID==nil || lockedID==target}
    func lock(_ on:Bool) throws {
        guard !on || canLock else{throw LabError("请先接入应用或测试包")}
        lockedID=on ? runID : nil
    }
    private var nextRun: (Peer,String,String)?

    func follow(_ peer: Peer, run: String) {
        guard accepts(run) else{error="当前应用已锁定";return}
        if busy {
            if runID == run && phase != .stopping { return }
            stop()
            nextRun = (peer,peer.link.token,run)
        } else {
            click = run != "desktop" && run != "desktop-control"
            start(peer, run:run)
        }
    }
    var samples = [Snapshot]()
    var logs = [String]()
    private var telemetry:(fps:Double,time:Date)?
    var appFPS:Double? {
        guard phase == .active,let telemetry,telemetry.time.timeIntervalSinceNow > -3 else{return nil}
        return telemetry.fps
    }
    static func parseFPS(_ text:String)->Double? {
        struct Event:Decodable {let deviceLabFps:Double}
        guard text.first=="{",text.utf8.count<=256,
              let event=try? JSONDecoder().decode(Event.self,from:Data(text.utf8)),
              (0...10000).contains(event.deviceLabFps) else{return nil}
        return event.deviceLabFps
    }
    var file: URL? {
        didSet {
            if file != oldValue {
                verified = false
                digest = ""
                progress = 0
                note = ""
                error = ""
            }
        }
    }
    var digest = ""
    var progress = 0
    var click = false
    var shot: Shot?
    var pending = false
    struct IncidentFolder {
        let url: URL
        let windowID: String
    }
    var archive: IncidentFolder?
    private weak var link: Workspace?
    private(set) var verified = false
    private var local = false
    init(_ feature: Feature) { self.feature = feature }

    func start(_ peer: Peer, run:String? = nil,restoring:Bool=false) {
        guard accepts(run) else {error="当前应用已锁定";return}
        guard !busy, peer.channels[feature.id] === self, peer.device.issue == nil else { return }
        local = peer.local
        guard !local || feature == .performance else { return }
        if !local && !peer.legacy && !peer.link.ready {
            guard !peer.link.busy else { return }
            error = ""
            peer.link.connect(peer, request: feature)
            return
        }
        if !local && !peer.legacy && feature == .performance {
            link = peer.link
            link?.resumeMonitor = true
        } else { link = nil }
        let address = peer.address(feature)
        var args: [String]
        switch feature {
        case .performance: args = local ? ["local"] : ["session",address,"--json"]
        case .window:
            if !restoring {peer.live.stop();peer.link.resumeWindow=nil}
            runID = run
            if desktop { click = false }
            if let run { args = ["run-window",address,run] }
            else { args = ["window",address] + (click ? ["--click"] : []) }
        case .package:
            guard let file else { return }
            args = ["send",address,file.path]
        case .logs:
            args = ["logs",address]
            if let archive {
                let window = peer.channels[Feature.window.id]
                guard window.phase == .active, !window.click, !window.session.isEmpty, window.session == archive.windowID else {
                    error = "请先连接这台设备的只读窗口"; return
                }
                args += ["--on-error", window.session, archive.url.path]
            }
        }
        if !local && !peer.legacy { args = ["--via",peer.link.token] + args }
        let job = Runner()
        runner = job
        phase = .opening
        note = local ? "采样中" : (feature == .package ? "计算文件摘要…" : "正在连接…")
        verified = false
        error = ""; code = ""; digest = ""; progress = 0
        telemetry=nil
        if !restoring {logs=[]; samples=[]}
        if restoring && feature == .logs {logs=Array(logs.suffix(499))+["— 连接恢复，断线期间日志可能缺失 —"]}
        session = ""; shot = nil
        do {
            try job.start(args, line: { [weak self] isStatus, lines in
                guard let self, self.phase != .stopping else { return }
                if !isStatus && self.feature == .logs {
                    guard self.phase == .active || self.phase == .waiting else { return }
                    let batch = lines.filter { $0.hasPrefix("[日志] ") }.map { String($0.dropFirst(5)) }
                    if let fps=batch.reversed().lazy.compactMap(Channel.parseFPS).first {self.telemetry=(fps,Date())}
                    self.logs = Array((self.logs + batch).suffix(500))
                } else {
                    for line in lines { self.receive(isStatus, line) }
                }
            }, end: { [weak self] status in self?.finish(status) })
        } catch { self.error = error.localizedDescription; finish(1) }
    }
    private func finish(_ status: Int32) {
        let stopped = phase == .stopping
        let opening = phase == .opening
        phase = .idle
        runner = nil; code = ""; session = ""; shot = nil; pending = false
        if stopped { error = "" }
        if !stopped && (status == 0 || opening) { link?.resumeMonitor = false }
        link = nil
        if !stopped && error.isEmpty && status != 0 { error = "连接结束，请检查测试机地址、端口和设备端状态" }
        if feature == .package && verified { note = "已保存 · SHA-256 一致" }
        else if stopped { note = feature == .package ? "发送已停止，请核对接收端" : "已停止" }
        else { note = error.isEmpty ? "会话已结束" : "" }
        if feature == .window {
            if owner?.live.runner != nil {owner?.live.pause()}
            let viewInstead = desktopControl && !stopped && nextRun == nil && (error.contains("允许桌面控制") || error.contains("未知操作") || error.contains("等待 Mac 指定应用"))
            click = false
            runID = nil
            if viewInstead, let owner, owner.link.ready { follow(owner,run:"desktop"); return }
            if let (peer,token,id) = nextRun {
                nextRun = nil
                if peer.link.ready && token == peer.link.token { follow(peer,run:id) }
            }
        }
        if feature == .logs { archive = nil }
    }
    func approve() {
        guard phase == .pairing, !code.isEmpty, let runner else { return }
        do {
            try runner.confirm()
            code = ""; phase = .waiting; note = "等待测试机确认…"
        } catch { self.error = error.localizedDescription }
    }
    func stop(interrupted:Bool=false) {
        if feature == .window {
            if interrupted {owner?.live.pause()} else {
                lockedID=nil;owner?.link.resumeWindow=nil;owner?.live.stop()
            }
        }
        if !interrupted && feature == .logs {owner?.link.resumeLogs=false}
        nextRun = nil
        if !interrupted {link?.resumeMonitor = false}
        guard let runner, phase != .stopping else { return }
        let graceful = !local && (phase == .active || phase == .waiting)
        phase = .stopping; code = ""; note = "正在停止…"
        runner.stop(graceful: graceful)
    }
    // stdout contains peer data. Only the CLI's separate stderr can change pairing state.
    private func receive(_ isStatus: Bool, _ line: String) {
        guard phase != .stopping, busy else { return }
        if !isStatus {
            guard phase == .waiting || phase == .active || local else { return }
            if feature == .performance,
                      let sample = try? JSONDecoder().decode(Snapshot.self, from: Data(line.utf8)) {
                phase = .active; note = "监控中"; session = sample.sessionId ?? ""
                samples.append(sample)
                samples.removeAll { $0.id < sample.id.addingTimeInterval(-60) }
            }
            return
        }
        if line.hasPrefix("Error: ") {
            let detail = String(line.dropFirst(7))
            if detail.contains("Connection refused") || detail.contains("timed out") || detail.contains("No route to host") {
                error = "无法连接，请核对地址、端口及 Windows 端是否正在等待"
            } else { error = detail }
            return
        }
        if line == "正在连接功能" { note = "正在连接…"; return }
        if line == "设备身份已验证", phase == .opening || phase == .waiting {
            phase = .waiting; note = "已验证，正在连接…"; return
        }
        if phase == .opening && line.range(of: #"^校验码  [A-F0-9]{4}(-[A-F0-9]{4}){7}$"#, options: .regularExpression) != nil {
            code = String(line.dropFirst(5)); phase = .pairing; note = "核对校验码"; return
        }
        if feature == .package && line.hasPrefix("SHA-256 ") { digest = String(line.dropFirst(8)) }
        guard phase == .waiting || phase == .active else { return }
        if feature == .window {
            if line.hasPrefix("等待 Windows") { note = "正在连接窗口…" }
            if line.range(of: #"^窗口会话 [0-9a-f]{24} "#, options: .regularExpression) != nil {
                session = String(line.split(separator: " ")[1])
                phase = .active; note = click || desktopControl ? "可操作" : "只读窗口"
                if let owner,let runID,!desktop,owner.link.ready {
                    owner.link.resumeWindow=runID
                    if owner.autoRecord {owner.live.play(owner,edge:1280)}
                }
            }
        } else if feature == .logs {
            if line.hasPrefix("日志已连接") {
                phase = .active; note = "接收中"
                owner?.link.resumeLogs = archive == nil && owner?.link.ready == true
            }
            if line.hasPrefix("已保存截图") { note = "已保存异常截图" }
            if line.hasPrefix("已记录异常") { note = "已记录异常" }
            if line.contains("失败") { error = line }
        } else if feature == .package {
            if line.hasPrefix("等待测试机核对") { note = "等待设备端接收" }
            if line.hasPrefix("传输 "), let value = Int(line.dropFirst(3).dropLast()) {
                progress = value; phase = .active; note = "传输中"
            }
            if line.hasPrefix("接收端 SHA-256 一致") { verified = true; progress = 100 }
        }
    }

    func capture(native: Bool = false) {
        guard feature == .window, phase == .active, !pending else { return }
        let id = session
        pending = true; error = ""; shot = nil; note = "正在截图…"
        DispatchQueue.global().async {
            let result = Result { try Shot.capture(id, native:native) }
            DispatchQueue.main.async {
                guard self.session == id, self.phase == .active else { return }
                self.pending = false; self.note = self.click ? "可操作" : "只读窗口"
                do { self.shot = try result.get() } catch { self.error = error.localizedDescription }
            }
        }
    }
    func input(_ frame: String, action: [String:Any]) {
        guard phase == .active, click, !pending, let shot, frame == shot.meta.frame else { return }
        guard ProcessInfo.processInfo.systemUptime - shot.time < 30 else {
            self.shot = nil; error = "截图已过期，请重新截图"; return
        }
        guard let data = try? JSONSerialization.data(withJSONObject: ["frame":frame,"action":action]) else {
            error = "输入无效"; return
        }
        let id = session, native = shot.meta.native == true
        pending = true; error = ""; note = "正在操作…"
        DispatchQueue.global().async {
            let sent = Result { try Runner.query(["input",id],input:data) }
            var next: Shot?
            if case .success = sent {
                Thread.sleep(forTimeInterval: 0.25)
                next = try? Shot.capture(id, native:native)
            }
            let result = next
            DispatchQueue.main.async {
                guard self.session == id, self.phase == .active else { return }
                self.pending = false; self.shot = result
                switch sent {
                case .success: self.note = result == nil ? "已投递，请重新截图核对" : "已刷新画面"
                case .failure(let e): self.error = e.localizedDescription; self.note = ""
                }
            }
        }
    }

    func request(_ frame: String, at p: CGPoint) {
        guard phase == .active, click, !pending, let shot, frame == shot.meta.frame,
              p.x >= 0, p.y >= 0, p.x < CGFloat(shot.meta.width), p.y < CGFloat(shot.meta.height) else { return }
        self.shot = nil
        guard ProcessInfo.processInfo.systemUptime - shot.time < 30 else { error = "截图已过期，请重新截图"; return }
        let id = session
        pending = true; error = ""; note = "正在投递…"
        DispatchQueue.global().async {
            let result = Result { try Runner.query(["click",id,frame,String(Int(p.x)),String(Int(p.y))]) }
            DispatchQueue.main.async {
                guard self.session == id, self.phase == .active else { return }
                self.pending = false
                switch result {
                case .success: self.note = "已投递，请重新截图核对"
                case .failure(let e): self.error = e.localizedDescription; self.note = ""
                }
            }
        }
    }
}
