import Foundation

// Rust owns the private Unix socket. Only the controller's main queue reads or
// mutates the inventory. No second store of addresses, keys or approval state.
final class ConsoleBridge {
    static var configuration: String? {
        let server: [String:Any] = ["command":Runner.executable.path, "args":["mcp-lab"]]
        let config = ["mcpServers":["device-lab":server]]
        guard let data = try? JSONSerialization.data(withJSONObject:config,
            options:[.prettyPrinted,.sortedKeys,.withoutEscapingSlashes]) else { return nil }
        return String(decoding:data, as:UTF8.self)
    }

    private let task = Process()
    private let input = Pipe()
    private var closing = false

    func start(_ inventory: Inventory) throws {
        let output = Pipe()
        task.executableURL = Runner.executable
        task.arguments = ["console-bridge"]
        task.standardInput = input
        task.standardOutput = output
        task.terminationHandler = { [weak self, weak inventory] _ in
            DispatchQueue.main.async {
                if self?.closing == false { inventory?.bridgeFailed = true }
            }
        }
        try task.run()
        DispatchQueue.global(qos: .userInitiated).async { [weak self, weak inventory] in
            var buffer = Data()
            while true {
                let chunk = output.fileHandleForReading.availableData
                if chunk.isEmpty { return }
                buffer.append(chunk)
                guard let end = buffer.firstIndex(of: 10) else { continue }
                let request = Data(buffer[..<end])
                buffer.removeSubrange(...end)
                let deadline = DispatchTime.now() + 2
                DispatchQueue.main.async {
                    guard let self, !self.closing, let inventory else { return }
                    var group:[LiveFeed.Frame]?
                    let response: [String:Any]
                    do {
                        guard DispatchTime.now() < deadline else { throw LabError("请求已超时") }
                        let command = try JSONDecoder().decode(Command.self, from: request)
                        if command.op=="replay" {
                            guard let peer=inventory.peers.first(where:{$0.device.pairingID==command.id}),
                                  let ms=Int(command.file ?? "") else{throw LabError("无效回放请求")}
                            group=try peer.live.history(ms)
                            response=[:]
                        } else {response = try command.perform(inventory)}
                    } catch { response = ["error":error.localizedDescription] }
                    DispatchQueue.global(qos: .userInitiated).async { [input = self.input,group] in
                        var reply=response
                        if let group {
                            do {reply=try LiveFeed.replay(group)}
                            catch {reply=["error":error.localizedDescription]}
                        }
                        do {
                            var bytes = try JSONSerialization.data(withJSONObject:reply,options:[.withoutEscapingSlashes])
                            bytes.append(10)
                            try input.fileHandleForWriting.write(contentsOf:bytes)
                        } catch { try? input.fileHandleForWriting.close() }
                    }
                }
            }
        }
    }

    func stop() {
        closing = true
        try? input.fileHandleForWriting.close()
    }
}

private struct Command: Decodable {
    let op, id: String
    let file: String?

    func perform(_ inventory: Inventory) throws -> [String:Any] {
        if op == "list" { return ["devices":inventory.peers.map { $0.summary }] }
        guard let peer = inventory.peers.first(where: { $0.device.pairingID == id }) else {
            throw LabError("设备不存在，请重新查询设备列表")
        }
        guard !peer.legacy else { throw LabError("该设备正在使用旧版临时连接") }
        let window = peer.channels[Feature.window.id]
        switch op {
        case "sshStart","sshRead","sshWrite","sshStop":
            return try peer.sshCall(op,file ?? "")
        case "closingApp":
            guard peer.link.ready, let file, window.phase == .active, window.click,
                  window.runID == "app:" + file else { throw LabError("请先核对并接入当前应用") }
            return ["token":peer.link.token, "address":peer.address(.performance)]
        case "closedApp":
            if peer.link.ready, let file, window.phase == .active,
               let run = window.runID, run.hasPrefix("app:"),
               file == peer.link.token + "/" + String(run.dropFirst(4)) { window.stop() }
            return window.report
        case "windowLock":
            guard file=="on" || file=="off" else{throw LabError("无效锁定请求")}
            try window.lock(file=="on")
            return ["locked":window.locked]
        case "desktop":
            guard window.accepts("desktop") else{throw LabError("当前应用已锁定")}
            guard peer.link.ready else { throw LabError("请先连接设备") }
            window.follow(peer,run:"desktop")
            return window.report
        case "project","switchTarget":
            guard op != "switchTarget" || !window.locked else{throw LabError("当前应用已锁定")}
            guard peer.link.ready else { throw LabError("请先连接设备") }
            return ["token":peer.link.token, "address":peer.address(.performance)]
        case "followRun", "refreshRun", "followApp":
            guard peer.link.ready, let file else { throw LabError("设备已断开") }
            let parts = file.split(separator:"/")
            guard parts.count == 2, parts[0] == peer.link.token,
                  parts[1].count == 24, parts[1].allSatisfy({ $0.isHexDigit }) else {
                throw LabError("连接已变化，请检查运行状态")
            }
            let target=(op == "followApp" ? "app:" : "") + String(parts[1])
            guard window.accepts(target) else{throw LabError("当前应用已锁定")}
            if op == "refreshRun" && window.busy { window.stop(interrupted:true) }
            window.follow(peer,run:target)
            return window.report
        case "connect":
            guard peer.paired else { throw LabError("请先在两端完成首次配对") }
            peer.link.startDebugging(peer)
        case "disconnect":
            peer.disconnect()
        case "status":
            return peer.details
        case "window":
            guard peer.link.ready, window.phase == .active, !window.session.isEmpty else {
                throw LabError(window.error.isEmpty ? "窗口未就绪，请查询设备状态" : window.error)
            }
            return ["sessionId":window.session, "interactive":window.click]
        case "send":
            let upload = peer.channels[Feature.package.id]
            guard peer.link.ready else { throw LabError("请先连接设备") }
            guard !upload.busy else { throw LabError("已有传输任务，请查询设备状态") }
            guard let file, file.hasPrefix("/"), !file.utf8.contains(0),
                  (file as NSString).pathExtension.lowercased() == "zip" else {
                throw LabError("请指定本机 ZIP 绝对路径")
            }
            upload.file = URL(fileURLWithPath:file)
            upload.start(peer)
            guard upload.busy else { throw LabError(upload.error) }
            return ["deviceId":id,"transfer":upload.report]
        default: throw LabError("未知控制台请求")
        }
        return peer.summary
    }
}

extension Peer {
    var paired: Bool {
        let home = ProcessInfo.processInfo.environment["HOME"] ?? NSHomeDirectory()
        let name = "pair-" + device.pairingID.lowercased() + ".v1"
        return FileManager.default.fileExists(atPath: home + "/.device-lab/" + name)
    }
    var summary: [String:Any] {
        ["deviceId":device.pairingID, "name":device.name, "address":address(.performance),
         "paired":paired, "legacy":legacy, "connected":link.ready, "mode":link.mode,
         "state":link.ready ? "connected" : link.awaitingApproval ? "awaitingApproval" :
            !link.code.isEmpty ? "pairing" : busy ? "busy" : "disconnected",
         "message":link.error.isEmpty ? link.note : link.error]
    }
    var details: [String:Any] {
        var info = summary
        info["replay"]=live.report
        info["appReportedFps"]=channels[Feature.logs.id].appFPS
        info["ssh"] = ["configured":device.sshConfigured && !link.p2p,"jobs":ssh.jobs.map { $0.summary }] as [String:Any]
        for (key, channel) in zip(["performance","window","transfer","logs"],channels) {
            info[key] = channel.report
        }
        return info
    }
}

private extension Channel {
    var report: [String:Any] {
        var info: [String:Any] = ["state":String(describing:phase), "message":note, "error":error]
        if feature == .package {
            info["progress"] = progress
            info["sha256"] = digest
            info["verified"] = verified
            info["filename"] = file?.lastPathComponent
        }
        if feature == .window {info["locked"]=locked}
        if let runID {
            if desktop { info["desktop"]=true; info["consolePointer"]=desktopControl }
            else if runID.hasPrefix("app:") {info["appId"]=String(runID.dropFirst(4))}
            else {info["runId"]=runID}
        }
        guard phase == .active else { return info }
        switch feature {
        case .window:
            info["interactive"] = click
            if let live = owner?.live, shot == nil, live.runner == nil, live.visible {
                info["message"] = "回放 · 只读"
                if error.isEmpty { info["error"] = live.error }
            }
        case .performance: info["sessionId"] = session
        case .logs:
            // Bound response size even if a single line is thousands of characters.
            var budget = 32768
            var recent = [String]()
            for line in logs.suffix(50).reversed() {
                let text = String(decoding:line.utf8.prefix(budget), as:UTF8.self)
                recent.append(text)
                budget -= min(budget,line.utf8.count)
                if budget == 0 { break }
            }
            info["lines"] = Array(recent.reversed())
        case .package: break
        }
        return info
    }
}
