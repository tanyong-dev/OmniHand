// Compiled into a separate local test executable. No test controls ship in the app.
import SwiftUI

@main struct Smoke {
    @MainActor static func wait(_ channel: Channel, _ check: () -> Bool) throws {
        let limit = Date().addingTimeInterval(12)
        while !check() {
            if !channel.error.isEmpty || Date() >= limit {
                throw LabError("timeout \(channel.feature) \(channel.phase) \(channel.note) \(channel.error)")
            }
            RunLoop.current.run(until: Date().addingTimeInterval(0.02))
        }
    }

    @MainActor static func picture(_ inventory: Inventory, _ folder: URL, _ name: String) throws {
        let size = CGSize(width: 1080, height: 700)
        let host = NSHostingView(rootView: Console(inventory:inventory).frame(width:size.width,height:size.height))
        let win = NSWindow(contentRect:CGRect(origin:.zero,size:size),styleMask:[.borderless], backing:.buffered,defer:false)
        win.contentView = host
        win.appearance = NSAppearance(named:name == "remote" ? .darkAqua : .aqua)
        host.layoutSubtreeIfNeeded()
        RunLoop.current.run(until: Date().addingTimeInterval(0.25))
        let bitmap = host.bitmapImageRepForCachingDisplay(in:host.bounds)!
        host.cacheDisplay(in:host.bounds,to:bitmap)
        try bitmap.representation(using:.png,properties:[:])!.write(to:folder.appendingPathComponent(name+".png"))
    }

    @MainActor static func main() {
        do { try run() }
        catch {
            FileHandle.standardError.write(Data("Failed: \(error)\n".utf8))
            exit(1)
        }
    }
    @MainActor static func run() throws {
        let args = CommandLine.arguments
        let mode = args[1], folder = URL(fileURLWithPath:args[2])
        let domain = "console.test.\(UUID())"
        let defaults = UserDefaults(suiteName:domain)!
        defer { defaults.removePersistentDomain(forName:domain) }
        let inventory = Inventory(defaults:defaults)
        defer { inventory.shutdown() }
        if mode=="parallel" {
            for port in args.dropFirst(3) {
                var item=Device(name:"host-"+port,ip:"127.0.0.1")
                item.ports[0]=port
                inventory.save(item)
                let peer=inventory.selected
                let monitor=peer.channel
                monitor.start(peer)
                try wait(monitor){!peer.link.code.isEmpty}
                let code=peer.link.code
                print(code);fflush(stdout)
                guard readLine()==code else{throw LabError("pair mismatch")}
                peer.link.approve()
                try wait(monitor){monitor.phase == .active}
            }
            let bridge=ConsoleBridge()
            try bridge.start(inventory)
            defer{bridge.stop()}
            let dir=folder.appendingPathComponent(".device-lab/console-v1.ipc")
            try wait(inventory.local.channel){FileManager.default.fileExists(atPath:dir.path)}
            print("ready");fflush(stdout)
            let deadline=Date().addingTimeInterval(45)
            while !FileManager.default.fileExists(atPath:folder.appendingPathComponent("done").path) {
                if Date()>deadline {throw LabError("parallel timeout")}
                RunLoop.current.run(until:Date().addingTimeInterval(0.02))
            }
            for p in inventory.peers {assert(!p.busy && inventory.forget(p))}
            return
        }
        if mode == "idle" {
            // Run with a dedicated HOME/TMPDIR and a fresh defaults suite, never the live bridge.
            let env = ProcessInfo.processInfo.environment
            guard env["HOME"] == folder.path, env["TMPDIR"] == folder.path,
                  folder.lastPathComponent.hasPrefix("dl-idle-"), inventory.peers.isEmpty else {
                throw LabError("isolated test home required")
            }
            _ = NSApplication.shared
            let host = NSHostingView(rootView: Console(inventory:inventory).frame(width:1080,height:695))
            let win = NSWindow(contentRect:CGRect(x:0,y:0,width:1080,height:695),
                               styleMask:[.borderless],backing:.buffered,defer:false)
            win.contentView = host
            host.layoutSubtreeIfNeeded()
            let bridge = ConsoleBridge()
            try bridge.start(inventory)
            defer { bridge.stop() }
            inventory.local.channel.start(inventory.local)
            try wait(inventory.local.channel) { inventory.local.channel.samples.count >= 5 }
            print("IDLE"); fflush(stdout)
            withExtendedLifetime(win) { RunLoop.current.run(until:Date().addingTimeInterval(7)) }
            guard !inventory.bridgeFailed else { throw LabError("bridge stopped") }
            return
        }
        if mode == "sshjobs" {
            // Opt-in test only, with a previously configured host and scratch folder.
            let dev=Device(name:"fixture",ip:args[3],sshProfile:args[4])
            let desk=SSHDesk()
            let channel=inventory.local.channel
            func start(_ spec:[String:Any],timeout:Int=10) throws -> SSHJob {
                let packet=try JSONSerialization.data(withJSONObject:["job":spec,"timeout":timeout])
                _ = try desk.call("sshStart",device:dev,value:String(decoding:packet,as:UTF8.self))
                return desk.jobs.last!
            }
            let exec=try start(["kind":"exec","shell":"powershell","cwd":args[2],"command":"[Console]::WriteLine('已连接'); Start-Sleep -Seconds 1; [Console]::Error.WriteLine('done'); exit 19"])
            try wait(channel) { exec.out.text.contains("已连接") || !exec.active }
            guard exec.active else { throw LabError(exec.err.text) }
            let part=try exec.report(0,0)
            try wait(channel) { !exec.active }
            let end=try exec.report(part["nextStdout"] as! Int,0)
            assert(exec.exit==19 && exec.err.text.contains("done") && end["stdout"] as? String=="")
            print("PASS streaming, separated streams, cursor, exit 19")
            let slow=try start(["kind":"exec","shell":"powershell","cwd":args[2],"command":"Start-Sleep -Seconds 3"],timeout:1)
            try wait(channel) { !slow.active }
            assert(slow.state=="timedOut")
            let term=try start(["kind":"terminal"])
            try wait(channel) { term.out.text.contains(">") || !term.active }
            try term.send("echo LAB_SESSION_%PROCESSOR_ARCHITECTURE%\r")
            try wait(channel) { term.out.text.contains("LAB_SESSION_AMD64") || !term.active }
            assert(term.active)
            desk.close()
            try wait(channel) { !term.active }
            assert(desk.jobs.isEmpty && term.state=="stopped")
            print("PASS task deadline, interactive write, disconnect cleanup")
            return
        }
        if mode == "ui" {
            assert(Channel.parseFPS(#"{"deviceLabFps":59.8}"#)==59.8)
            assert(Channel.parseFPS(#"{"deviceLabFps":-1}"#)==nil)
            assert(Channel.parseFPS("FPS 60")==nil)
            let ring=LiveFeed()
            let began=Date()
            for i in 0...33 {
                ring.add(.init(time:began.addingTimeInterval(Double(i)),jpeg:Data([0,1]),cpu:nil,gpu:nil,log:nil))
            }
            assert(ring.frames.count == 31 && ring.total == 62)
            ring.pause()
            ring.position=0
            assert(ring.current!.time==began.addingTimeInterval(3))
            ring.stop()
            assert(ring.frames.isEmpty && !ring.visible)
            for i in 0...90 {
                ring.add(.init(time:began.addingTimeInterval(Double(i)/30),jpeg:Data([i==45 ? 255:0]),cpu:nil,gpu:nil,log:nil))
            }
            ring.pause()
            let flash=try ring.history(1500)
            assert(flash.count==1 && flash.first?.jpeg==Data([255]))
            assert((try? ring.history(3100))==nil)
            ring.stop()
            print("PASS single-frame flash, frozen replay, expiration")
            let attempt=Workspace()
            assert(!attempt.restore("not-a-session/1/0"))
            let session=String(repeating:"a",count:24)
            assert(!attempt.restore(session + "/1/0"))
            assert(attempt.restore(session + "/" + String(Date().timeIntervalSince1970+350) + "/1"))
            assert(attempt.resumeMonitor && attempt.checkpoint != nil)
            attempt.stop()
            assert(attempt.checkpoint == nil)
            var bytes=OutputTail()
            bytes.append(Data([0xe4,0xb8]))
            let partial=try bytes.read(0,ended:false)
            assert(partial.1==0)
            bytes.append(Data([0xad]))
            let whole=try bytes.read(0,ended:false)
            assert(whole.0=="中" && whole.1==3)
            bytes.append(Data(repeating:65,count:300000))
            let cut=try bytes.read(0,ended:true)
            assert(cut.2 && cut.0.utf8.count==32768)
            assert(Device(name:"test",ip:"127.0.0.1",sshProfile:"-bad").issue != nil)

            _ = NSApplication.shared
            let data = Data(ConsoleBridge.configuration!.utf8)
            let config = try JSONSerialization.jsonObject(with:data) as! [String:[String:[String:Any]]]
            let server = config["mcpServers"]!["device-lab"]!
            assert(server["command"] as? String == Runner.executable.path)
            assert(server["args"] as? [String] == ["mcp-lab"])
            for ip in ["8.8.8.8","192.168.01.1","172.32.0.1","127.0.0.1; echo"] {
                assert(Device(name:"bad",ip:ip).issue != nil)
            }
            var device = Device(name:"测试机",ip:"192.168.1.22")
            inventory.save(device)
            inventory.save(Device(name:"重复",ip:device.ip))
            assert(inventory.peers.count == 1)
            device.name = "Windows 测试机"
            device.sshProfile = "demo-win"
            inventory.save(device)
            assert(Inventory(defaults:defaults).peers[0].device == device)
            try picture(inventory,folder,"remote")
            let preview = inventory.selected
            preview.tab = .window
            preview.channel.click = true
            let sample = try Data(contentsOf:folder.appendingPathComponent("remote.png"))
            preview.channel.shot = Shot(meta:.init(frame:"fixture",width:1080,height:700), data:sample)
            try picture(inventory,folder,"input")
            preview.channel.shot = nil
            inventory.remove(inventory.selected)
            assert(Inventory(defaults:defaults).peers.isEmpty)
            let channel = inventory.local.channel
            channel.start(inventory.local)
            try wait(channel) { channel.samples.count >= 5 }
            assert(channel.samples.last!.current.totalBytes > 0)
            try picture(inventory,folder,"local")
            channel.stop()
            try wait(channel) { !channel.busy }
            return
        }
        let feature: Feature = ["logs","incident"].contains(mode) ? .logs : mode == "send" ? .package : mode == "window" ? .window : .performance
        var device = Device(name:"fixture",ip:"127.0.0.1")
        if mode == "mcp",ProcessInfo.processInfo.environment["LAB_FIXTURE_ASK"] == "1" {
            device.sshProfile = "mismatch-device-lab.invalid"
        }
        device.ports[feature.id] = args[3]
        if mode == "incident" { device.ports[1] = args[4] }
        inventory.save(device)
        let peer = inventory.selected
        peer.legacy = !["trusted","mcp"].contains(mode)
        peer.tab = feature
        let c = peer.channel
        if mode == "send" { c.file = folder.appendingPathComponent("sample.zip") }
        if mode == "window" { c.click = true }
        if mode == "incident" {
            let window = peer.channels[1]
            window.start(peer)
            try wait(window) { window.phase == .pairing }
            print(window.code); fflush(stdout)
            guard readLine() == window.code else { throw LabError("window mismatch") }
            window.approve()
            try wait(window) { window.phase == .active }
            c.archive = .init(url:folder.appendingPathComponent("events"), windowID:window.session)
        }
        c.start(peer)
        if mode == "mcp" {
            try wait(c) { !peer.link.code.isEmpty }
            let code = peer.link.code
            print(code); fflush(stdout)
            guard readLine() == code else { throw LabError("hub pair mismatch") }
            peer.link.approve()
            try wait(c) { !c.samples.isEmpty }
            peer.disconnect()
            try wait(c) { !peer.busy }
            let bridge = ConsoleBridge()
            try bridge.start(inventory)
            defer { bridge.stop() }
            inventory.save(Device(name:"unpaired", ip:"127.0.0.2"))
            let socket = folder.appendingPathComponent(".device-lab/console-v1.ipc")
            try wait(c) { FileManager.default.fileExists(atPath:socket.path) }
            print("ready"); fflush(stdout)
            let interrupt=folder.appendingPathComponent("interrupt")
            let limit = Date().addingTimeInterval(115)
            while !FileManager.default.fileExists(atPath:folder.appendingPathComponent("done").path) {
                if FileManager.default.fileExists(atPath:interrupt.path) {
                    try FileManager.default.removeItem(at:interrupt)
                    peer.link.runner?.stop(graceful:true)
                }
                if Date() > limit || inventory.bridgeFailed { throw LabError("bridge stopped or timed out") }
                RunLoop.current.run(until:Date().addingTimeInterval(0.02))
            }
            assert(!peer.busy && inventory.forget(peer))
            return
        }
        if mode == "trusted" {
            try wait(c) { !peer.link.code.isEmpty }
            let code = peer.link.code
            print(code); fflush(stdout)
            guard readLine() == code else { throw LabError("hub pair mismatch") }
            peer.link.approve()
            try wait(c) { c.samples.count >= 2 }
            if ProcessInfo.processInfo.environment["LAB_TEST_CONTINUITY"] == "1" {
                assert(peer.link.mode=="审批授权")
                let initial=peer.link.token
                let watchdog=Channel(.performance)
                peer.link.runner?.stop(graceful:true)
                try wait(watchdog){peer.link.ready && peer.link.token != initial && c.phase == .active && c.samples.count >= 3}
                assert(!peer.link.awaitingApproval && peer.link.mode=="审批授权")
                inventory.shutdown()
                let restarted=Inventory(defaults:defaults)
                restarted.restoreConnections()
                let restored=restarted.peers[0]
                try wait(watchdog){restored.link.ready && restored.channel.samples.count >= 1}
                assert(restored.link.mode=="审批授权" && !restored.link.awaitingApproval)
                restored.disconnect()
                try wait(watchdog){!restored.busy}
                restarted.shutdown()
                let afterStop=Inventory(defaults:defaults)
                afterStop.restoreConnections()
                assert(!afterStop.peers[0].link.busy)
                assert(afterStop.forget(afterStop.peers[0]))
                return
            }
            assert(peer.link.mode == "完全授权")
            let logs = peer.channels[3], send = peer.channels[2], window = peer.channels[1]
            let token = peer.link.token
            logs.start(peer)
            try wait(logs) { logs.logs.contains("共享通道测试") }
            send.file = folder.appendingPathComponent("sample.zip")
            send.start(peer)
            try wait(send) { !send.busy }
            assert(send.note.contains("已保存"))
            window.start(peer)
            try wait(c) { !window.busy }
            assert(window.error.contains("请选择测试窗口"))
            window.click = true
            window.start(peer)
            try wait(window) { window.phase == .active }
            window.capture()
            try wait(window) { window.shot != nil }
            let frame = window.shot!
            window.request(frame.meta.frame, at:CGPoint(x:5,y:6))
            try wait(window) { !window.pending }
            assert(window.note.contains("已投递"))
            window.capture()
            try wait(window) { window.shot != nil }
            assert(window.shot!.data != frame.data)
            for action:[String:Any] in [["kind":"text","text":"中文 🚀"],["kind":"drag","x":1,"y":2,"to_x":38,"to_y":48]] {
                let before = window.shot!
                window.input(before.meta.frame,action:action)
                try wait(window) { !window.pending }
                assert(window.shot!.data != before.data && window.shot!.meta.frame != before.meta.frame)
            }
            let live=LiveFeed()
            live.play(peer,edge:640)
            try wait(window) { live.frames.count >= 5 || !live.error.isEmpty }
            guard live.error.isEmpty else {throw LabError(live.error)}
            live.pause()
            assert(live.runner == nil && live.frames.count >= 5)
            let image = NSImage(data:live.current!.jpeg)
            assert(image?.size.width == 128 && image?.size.height == 72)
            live.stop()
            let windows = try Runner.query(["available-windows",token,peer.address(.performance)])
            let rows = try JSONDecoder().decode(RemoteWindows.self,from:windows)
            assert(rows.windows.count==2)
            let catalog = try Runner.query(["extension-request",token,peer.address(.performance)],
                                           input:Data(#"{"op":"list"}"#.utf8))
            let entries = try JSONDecoder().decode(ExtensionPanel.Inventory.self,from:catalog).extensions
            assert(entries.contains { $0.id == "device-lab.browser" && $0.state == "missing" && !$0.enabled })
            print("PASS extension panel inventory over approved connection")
            assert(peer.link.token == token && c.phase == .active && logs.phase == .active)
            print("PASS streaming JPEG, pausing, decoding and window menu")
            peer.disconnect()
            try wait(c) { !peer.busy }
            let next = Inventory(defaults: defaults)
            let saved = next.peers[0]
            let perf = saved.channel
            perf.start(saved)
            try wait(perf) { perf.samples.count >= 2 || !saved.link.code.isEmpty }
            assert(perf.phase == .active && saved.link.code.isEmpty)
            let before = perf.session
            // Simulate unexpected loss of the device broker without invoking
            // the user-facing disconnect, which explicitly disables retries.
            saved.link.runner?.stop(graceful:true)
            try wait(c) { perf.session != before && perf.samples.count >= 2 && perf.phase == .active }
            assert(saved.link.ready && saved.link.code.isEmpty && !perf.session.isEmpty)
            saved.disconnect()
            try wait(perf) { !saved.busy }
            assert(next.forget(saved))
            return
        }
        try wait(c) { c.phase == .pairing }
        assert(c.samples.isEmpty && c.logs.isEmpty)
        print(c.code); fflush(stdout)
        if mode == "cancel" {
            c.stop()
        } else {
            guard readLine() == c.code else { throw LabError("mismatched code") }
            c.approve()
            switch mode {
            case "send":
                try wait(c) { !c.busy }
                assert(c.progress == 100 && c.digest.count == 64 && c.note.contains("已保存"))
            case "incident":
                try wait(c) { c.phase == .active }
                print("ready"); fflush(stdout)
                try wait(c) { c.note == "已保存异常截图" }
                peer.channels[1].stop()
                try wait(peer.channels[1]) { !peer.channels[1].busy }
            case "logs":
                try wait(c) { c.phase == .active }
                print("ready"); fflush(stdout)
                try wait(c) { c.logs.last == "终点" }
                assert(c.logs.count == 500 && c.logs[497].hasPrefix("校验码") && c.phase == .active && c.code.isEmpty)
            case "window":
                try wait(c) { c.phase == .active }
                c.capture()
                try wait(c) { c.shot != nil }
                let shot = c.shot!
                let size = CGSize(width:256,height:200)
                assert(shot.pixel(CGPoint(x:1,y:1),in:size) == nil)
                let hit = shot.pixel(CGPoint(x:10,y:40),in:size)!
                assert(hit == CGPoint(x:5,y:6))
                c.request(shot.meta.frame,at:hit)
                try wait(c) { !c.pending }
                assert(c.shot == nil && c.note.contains("已投递"))
                c.capture()
                try wait(c) { c.shot != nil }
                assert(c.shot!.data != shot.data)
            default:
                try wait(c) { c.samples.count >= 2 }
                assert(c.samples.last!.current.totalBytes > 0 && c.session.count == 24)
                inventory.remove(peer)
                assert(inventory.peers.count == 1)
            }
            c.stop()
        }
        try wait(c) { !c.busy }
        assert(c.code.isEmpty && c.shot == nil && c.error.isEmpty)
    }
}
