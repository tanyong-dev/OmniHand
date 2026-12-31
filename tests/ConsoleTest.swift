// Compiled into a separate local test executable. No test controls ship in the app.
import SwiftUI
import CryptoKit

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

    // An off-screen key window receives only local synthetic events, never OS-wide input.
    final class TestWindow: NSWindow {
        var focused = true
        override var isKeyWindow: Bool { focused }
    }
    final class WheelEvent: NSEvent {
        var point = CGPoint.zero
        var delta: CGFloat = -5
        override var type: NSEvent.EventType { .scrollWheel }
        override var locationInWindow: NSPoint { point }
        override var modifierFlags: NSEvent.ModifierFlags { [] }
        override var phase: NSEvent.Phase { .began }
        override var momentumPhase: NSEvent.Phase { [] }
        override var timestamp: TimeInterval { ProcessInfo.processInfo.systemUptime }
        override var hasPreciseScrollingDeltas: Bool { true }
        override var scrollingDeltaX: CGFloat { 0 }
        override var scrollingDeltaY: CGFloat { delta }
    }
    @MainActor static func testPreview(_ peer: Peer, _ channel: Channel) throws {
        _ = NSApplication.shared
        let live = peer.live
        let target = PreviewTarget(channel)!
        let stream = live.runner
        let original = live.frames.count
        let host = NSHostingView(rootView:WindowView(peer:peer,channel:channel,legacy:false).frame(width:840,height:650))
        let win = TestWindow(contentRect:CGRect(x:0,y:0,width:840,height:650),styleMask:[.borderless],backing:.buffered,defer:false)
        win.contentView = host
        defer { win.contentView = nil }
        host.layoutSubtreeIfNeeded()
        func surface(_ view: NSView) -> PreviewInput.Surface? {
            if let pad = view as? PreviewInput.Surface { return pad }
            for child in view.subviews { if let pad = surface(child) { return pad } }
            return nil
        }
        try wait(channel) { surface(host) != nil }
        let pad = surface(host)!
        let size = pad.bounds.size
        assert(abs(size.width/size.height - 128/72.0) < 0.01 && size.width < 800)
        let center = CGPoint(x:size.width/2,y:size.height/2)
        assert(host.hitTest(pad.convert(center,to:host)) === pad)
        assert(PreviewGesture.point(CGPoint(x:-1,y:5),in:size) == nil)
        assert(PreviewGesture.point(CGPoint(x:size.width,y:5),in:size) == nil)
        func event(_ type:NSEvent.EventType, _ count:Int=1, _ location:CGPoint?=nil) -> NSEvent {
            NSEvent.mouseEvent(with:type,location:pad.convert(location ?? center,to:nil),modifierFlags:[],
                timestamp:ProcessInfo.processInfo.systemUptime,windowNumber:win.windowNumber,
                context:nil,eventNumber:1,clickCount:count,pressure:1)!
        }
        func click(_ count:Int=1) {
            pad.mouseDown(with:event(.leftMouseDown,count))
            pad.mouseUp(with:event(.leftMouseUp,count))
        }
        func color() throws -> Int {
            let shot = try Shot.capture(channel.session)
            let png = NSBitmapImageRep(data:shot.data)!
            return Int(png.bitmapData![0])
        }
        let before = try color()
        click()
        try wait(channel) { channel.pending }
        try wait(channel) { !channel.pending }
        click(); click(2)
        assert(channel.pending)
        try wait(channel) { !channel.pending }
        pad.rightMouseDown(with:event(.rightMouseDown))
        pad.rightMouseUp(with:event(.rightMouseUp))
        assert(channel.pending)
        try wait(channel) { !channel.pending }
        let end = CGPoint(x:size.width*0.8,y:size.height*0.25)
        pad.mouseDown(with:event(.leftMouseDown))
        pad.mouseDragged(with:event(.leftMouseDragged,1,end))
        pad.mouseUp(with:event(.leftMouseUp,1,end))
        assert(channel.pending)
        try wait(channel) { !channel.pending }
        let img = NSBitmapImageRep(data:live.current!.jpeg)!.cgImage!
        let start = CGPoint(x:0.25,y:0.75)
        let drag = PreviewGesture(image:img,time:Date(),start:start,action:.drag(CGPoint(x:0.8,y:0.25)))
        let shot = try Shot.capture(channel.session)
        let json = try JSONSerialization.jsonObject(with:drag.payload(for:shot)) as! [String:Any]
        let a = json["action"] as! [String:Any]
        assert(a["x"] as? Int == 32 && a["y"] as? Int == 54 && a["to_x"] as? Int == 102 && a["to_y"] as? Int == 18)
        let wheel = PreviewGesture(image:img,time:Date(),start:start,action:.scroll(-2))
        let scroll = WheelEvent()
        scroll.point = pad.convert(center,to:nil)
        pad.scrollWheel(with:scroll)
        assert(channel.pending)
        channel.liveInput(wheel,target:target) { true }
        try wait(channel) { !channel.pending }
        let expired = PreviewGesture(image:img,time:Date().addingTimeInterval(-5),start:start,action:.click)
        channel.liveInput(expired,target:target) { true }
        assert(!channel.pending && channel.error.contains("过期"))
        channel.error = ""
        let white = NSBitmapImageRep(data:shot.data)!
        memset(white.bitmapData!,255,white.bytesPerRow*white.pixelsHigh)
        let changed = PreviewGesture(image:white.cgImage!,time:Date(),start:start,action:.click)
        assert((try? changed.payload(for:shot)) == nil)
        func blank(_ width:Int, _ height:Int) -> Shot {
            let bitmap = NSBitmapImageRep(bitmapDataPlanes:nil,pixelsWide:width,pixelsHigh:height,
                bitsPerSample:8,samplesPerPixel:3,hasAlpha:false,isPlanar:false,colorSpaceName:.deviceRGB,bytesPerRow:0,bitsPerPixel:0)!
            memset(bitmap.bitmapData!,0,bitmap.bytesPerRow*height)
            return Shot(meta:.init(frame:"scaled",width:width,height:height),data:bitmap.representation(using:.png,properties:[:])!)
        }
        let scaled = try JSONSerialization.jsonObject(with:drag.payload(for:blank(256,144))) as! [String:Any]
        let scaledAction = scaled["action"] as! [String:Any]
        assert(scaledAction["x"] as? Int == 64 && scaledAction["y"] as? Int == 108)
        let mismatch = blank(128,60)
        assert((try? drag.payload(for:mismatch)) == nil)
        pad.mouseDown(with:event(.leftMouseDown))
        pad.mouseUp(with:event(.leftMouseUp,1,CGPoint(x:-10,y:10)))
        assert(!channel.pending)
        click()
        win.focused = false
        RunLoop.main.run(until:Date().addingTimeInterval(NSEvent.doubleClickInterval+0.1))
        assert(!channel.pending && channel.shot == nil && live.runner === stream && live.frames.count > original)
        assert(channel.error.isEmpty)
        win.focused = true
        channel.click = false
        assert(PreviewTarget(channel) == nil)
        channel.click = true
        channel.liveInput(wheel,target:target) { true }
        assert(channel.pending)
        live.pause()
        assert(PreviewTarget(channel) == nil)
        assert((peer.details["window"] as? [String:Any])?["message"] as? String == "回放 · 只读")
        try wait(channel) { !channel.pending }
        let after = try color()
        assert(after == before + 5)
        // Cancel JPEG consumers at different points in the polling cycle.
        for delay in [0.0,0.015,0.04,0.055,0.08,0.11] {
            live.play(peer,edge:640,retry:false)
            try wait(channel) { live.codec=="JPEG" && live.runner != nil && PreviewTarget(channel) != nil }
            RunLoop.main.run(until:Date().addingTimeInterval(delay))
            live.pause()
            guard try color()==after else {throw LabError("lost channel")}
        }
        live.play(peer,edge:640)
        assert(PreviewTarget(channel) == nil)
        try wait(channel) { PreviewTarget(channel) != nil }
        assert(PreviewTarget(channel) != target)
        channel.liveInput(wheel,target:target) { true }
        assert(!channel.pending)
        live.pause()
        print("PASS live click, native double/right click, drag, wheel, no duplicate, focus, pause, stale image")
    }

    @MainActor static func testDesktop(_ peer: Peer, _ channel: Channel) throws {
        channel.stop()
        try wait(channel){ !channel.busy }
        let size = CGSize(width:810,height:490)
        let host=NSHostingView(rootView:WindowView(peer:peer,channel:channel,legacy:false,available:size)
            .frame(width:size.width,height:size.height))
        let win=TestWindow(contentRect:CGRect(origin:.zero,size:size),styleMask:[.borderless],backing:.buffered,defer:false)
        win.contentView=host
        defer {win.contentView=nil}
        func surface(_ v:NSView)->DesktopInput.Surface? {
            if let pad=v as? DesktopInput.Surface {return pad}
            for child in v.subviews {if let pad=surface(child) {return pad}}
            return nil
        }
        host.layoutSubtreeIfNeeded()
        try wait(channel){ surface(host) != nil && peer.live.frames.count>=2 }
        let pad=surface(host)!
        assert(channel.desktopControl && !channel.click && !channel.canLock)
        assert(pad.bounds.height>420 && pad.bounds.width<=size.width)
        func event(_ type:NSEvent.EventType,_ x:CGFloat)->NSEvent {
            let point=pad.convert(CGPoint(x:pad.bounds.width*x,y:pad.bounds.midY),to:nil)
            return NSEvent.mouseEvent(with:type,location:point,modifierFlags:[],timestamp:ProcessInfo.processInfo.systemUptime,
                windowNumber:win.windowNumber,context:nil,eventNumber:1,clickCount:1,pressure:1)!
        }
        func color()throws->Int {
            let shot=try Shot.capture(channel.session)
            return Int(NSBitmapImageRep(data:shot.data)!.bitmapData![0])
        }
        let initial=try color()
        var wheel = PreviewScroll()
        func ticks(_ delta:CGFloat,_ t:Double,precise:Bool=true)->Int {
            wheel.ticks(delta:delta,precise:precise,time:t,began:false,limit:6)
        }
        assert(ticks(4,0)==1 && ticks(15,0.02)==0 && ticks(10,0.04)==1)
        assert(ticks(-3,0.06) == -1 && ticks(-2,1) == -1)
        assert(ticks(1,2,precise:false)==1 && ticks(2,2.05,precise:false)==2)
        assert(ticks(-400,3) == -6 && ticks(0,3.1)==0)
        let scroll = WheelEvent()
        scroll.point=pad.convert(CGPoint(x:pad.bounds.midX,y:pad.bounds.midY),to:nil)
        pad.scrollWheel(with:scroll)
        try wait(channel) { (try? color()) == initial+1 }
        scroll.delta=5
        pad.scrollWheel(with:scroll)
        try wait(channel) { (try? color()) == initial+2 }
        let baseline=try color()
        pad.mouseMoved(with:event(.mouseMoved,0.25))
        pad.mouseDown(with:event(.leftMouseDown,0.25))
        pad.mouseUp(with:event(.leftMouseUp,0.25))
        pad.rightMouseDown(with:event(.rightMouseDown,0.25))
        pad.rightMouseUp(with:event(.rightMouseUp,0.25))
        pad.mouseDown(with:event(.leftMouseDown,0.25))
        pad.mouseDragged(with:event(.leftMouseDragged,0.5))
        pad.mouseUp(with:event(.leftMouseUp,0.75))
        try wait(channel) { (try? color()) == baseline+6 }
        let none=NSRange(location:NSNotFound,length:0)
        func key(_ code:UInt16,_ char:String,_ flags:NSEvent.ModifierFlags=[])->NSEvent {
            NSEvent.keyEvent(with:.keyDown,location:.zero,modifierFlags:flags,timestamp:0,
                windowNumber:win.windowNumber,context:nil,characters:char,charactersIgnoringModifiers:char,
                isARepeat:false,keyCode:code)!
        }
        assert(win.firstResponder === pad)
        pad.setMarkedText("zhong",selectedRange:NSRange(location:5,length:0),replacementRange:none)
        assert(pad.hasMarkedText())
        pad.insertText("中文🧪",replacementRange:none)
        assert(!pad.hasMarkedText())
        assert(pad.performKeyEquivalent(with:key(0,"a",.command)))
        pad.keyDown(with:key(36,"\r"))
        try wait(channel) { (try? color()) == baseline+21 }
        assert(!pad.performKeyEquivalent(with:key(12,"q",.command)))
        win.focused=false
        pad.scrollWheel(with:scroll)
        pad.insertText("中文🧪",replacementRange:none)
        pad.mouseDown(with:event(.leftMouseDown,0.25))
        pad.mouseUp(with:event(.leftMouseUp,0.25))
        RunLoop.main.run(until:Date().addingTimeInterval(0.15))
        let after=try color()
        assert(after==baseline+21)
        win.focused=true
        pad.mouseDown(with:event(.leftMouseDown,0.25))
        pad.mouseDragged(with:event(.leftMouseDragged,0.5))
        try wait(channel) { (try? color()) == baseline+23 }
        NotificationCenter.default.post(name:NSWindow.didResignKeyNotification,object:win)
        try wait(channel) { (try? color()) == baseline+24 }
        channel.follow(peer,run:"desktop")
        try wait(channel){channel.phase == .active && channel.runID=="desktop"}
        assert(PreviewTarget(channel)==nil)
        let readOnly=try DesktopInput.Worker(session:channel.session)
        let sent=try readOnly.exchange(Data("{\"x\":123,\"y\":100,\"action\":\"click\"}\n".utf8))
        assert(!sent)
        let typed=try readOnly.exchange(Data("{\"vk\":13,\"mods\":0}\n".utf8))
        assert(!typed)
        print("PASS desktop mouse and keyboard, IME, shortcut and read-only isolation")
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
        if mode == "device-id" {
            guard let code = readLine(), let secret = readLine() else { throw LabError("missing invitation") }
            let number = DeviceLogin.compact(code)
            let peer = Peer(Device(name:"Test Windows",crossNetwork:true,number:number))
            peer.inventory = inventory
            peer.link.connect(peer,password:DeviceLogin.compact(secret))
            let deadline = Date().addingTimeInterval(30)
            while !peer.link.ready && peer.link.busy && Date()<deadline {
                RunLoop.current.run(until:Date().addingTimeInterval(0.02))
            }
            guard peer.link.ready && peer.link.p2p && peer.paired && inventory.selected === peer else {
                throw LabError("ID login failed " + peer.link.error)
            }
            assert(peer.device.issue == nil && !peer.device.ip.isEmpty)
            let saved = Inventory(defaults:defaults)
            assert(saved.peers.first?.device.number == number)
            assert(!String(decoding:defaults.data(forKey:"deviceLab.devices.v1")!,as:UTF8.self).contains(secret))
            peer.disconnect()
            print("PASS device ID login and paired device persistence")
            return
        }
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
            let pasteboard = NSPasteboard.withUniqueName()
            defer { pasteboard.releaseGlobally() }
            assert(DesktopCopyButton.copy("123 456 789",password:false,to:pasteboard))
            assert(pasteboard.string(forType:.string) == "123456789")
            assert(!DesktopCopyButton.copy("",password:true,to:pasteboard))
            assert(!DesktopCopyButton.copy("ExampleOnly-0123456",password:true,to:pasteboard))
            assert(pasteboard.string(forType:.string) == "123456789")
            assert(DesktopCopyButton.copy("ABCDEFGHJKLM2345",password:true,to:pasteboard))
            assert(pasteboard.string(forType:.string) == "ABCDEFGHJKLM2345")
            assert(pasteboard.types?.contains(.init("org.nspasteboard.ConcealedType")) == true)
            print("PASS local ID and random password copy on isolated pasteboard")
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
            let waiting=Workspace()
            assert(waiting.restore(session + "/" + String(Date().timeIntervalSince1970+0.15) + "/1"))
            waiting.waitForMove()
            assert(waiting.busy)
            try wait(Channel(.performance)) { !waiting.busy }
            assert(waiting.checkpoint == nil && waiting.error.contains("过期"))
            let manual=Workspace()
            manual.waitForMove()
            manual.stop()
            assert(!manual.busy && manual.note.isEmpty && manual.error.isEmpty)
            print("PASS expired approval and explicit disconnect while searching for a moved device")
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
            assert(DeviceLogin.compact("123 456-789") == "123456789")
            assert(DeviceLogin.validNumber("123456789") && !DeviceLogin.validNumber("012345678"))
            assert(DeviceLogin.validPassword(DeviceLogin.compact("abcd efgh jklm npqr")))
            assert(!DeviceLogin.validPassword("1111111111111111"))
            let numbered = Device(name:"One",ip:"192.168.1.5",number:"123456789")
            assert(!numbered.conflicts(with:Device(name:"Two",ip:"192.168.1.5",number:"123456780")))
            assert(numbered.conflicts(with:Device(name:"One",ip:"192.168.2.5",number:"123456789")))
            assert(Device(name:"test",ip:"127.0.0.1",sshProfile:"-bad").issue != nil)

            _ = NSApplication.shared
            let data = Data(ConsoleBridge.configuration!.utf8)
            let config = try JSONSerialization.jsonObject(with:data) as! [String:[String:[String:Any]]]
            let server = config["mcpServers"]!["device-lab"]!
            assert(server["command"] as? String == Runner.executable.path)
            assert(server["args"] as? [String] == ["mcp-lab"])
            for ip in ["8.8.8.8","192.168.01.1","172.32.0.1","127.0.0.1; echo"] {
                assert(Device(name:"bad",ip:ip).issue != nil)
                assert(ManualRoute.sourceIPv4(for:ip) == nil)
            }
            assert(ManualRoute.sourceIPv4(for:"127.0.0.1") == "127.0.0.1")
            assert(ManualRoute.crossSubnetSource(for:"127.0.0.1") == nil)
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
                let screen=peer.channels[Feature.window.id]
                screen.follow(peer,run:"desktop-control")
                try wait(watchdog){screen.phase == .active && screen.runID=="desktop"}
                assert(!screen.click && PreviewTarget(screen)==nil)
                screen.stop()
                try wait(watchdog){!screen.busy}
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
            window.shot = nil
            let live=peer.live
            live.play(peer,edge:640)
            try wait(window) { live.frames.count >= 5 || !live.error.isEmpty }
            guard live.error.isEmpty else {throw LabError(live.error)}
            do { try testPreview(peer,window) }
            catch { throw LabError("window preview (\(window.phase), session length \(window.session.count), \(window.note), \(window.error), connected \(peer.link.ready), \(peer.link.error)): \(error)") }
            assert(live.runner == nil && live.frames.count >= 5)
            let image = NSImage(data:live.current!.jpeg)
            assert(image?.size.width == 128 && image?.size.height == 72)
            live.stop()
            do { try testDesktop(peer,window) }
            catch { throw LabError("desktop preview (\(window.phase), session length \(window.session.count)): \(error)") }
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
            // A real Rust test host generates the exact discovery record. Simulate
            // the old endpoint going stale without making any external connection.
            let notice=try String(contentsOf:folder.appendingPathComponent("service.txt"),encoding:.utf8).split(separator:" ")
            let target=NearbyHost(id:String(notice[0]),ip:"127.0.0.1",port:Int(args[3])!,tag:String(notice[1]))!
            var stale=peer.device
            stale.ports[0] = args[3]=="47326" ? "47327" : "47326"
            inventory.save(stale)
            let next = Inventory(defaults: defaults)
            let saved = next.peers[0]
            saved.refreshHint()
            try wait(c) { saved.hint != nil }
            let fake=NearbyHost(id:target.id,ip:"127.0.0.1",port:Int(stale.ports[0])!,tag:target.tag)!
            next.updateNearby([fake])
            assert(saved.candidate == nil && !saved.busy)
            next.updateNearby([target])
            assert(saved.candidate==target && !saved.busy && saved.device==stale)
            let perf = saved.channel
            perf.start(saved)
            assert(saved.device==stale)
            try wait(perf) { perf.samples.count >= 2 || !saved.link.code.isEmpty }
            assert(perf.phase == .active && saved.link.code.isEmpty)
            assert(saved.device == peer.device && Inventory(defaults:defaults).peers[0].device == peer.device)
            print("PASS stale endpoint replacement only after authenticated reconnect")
            let before = perf.session
            if let port=ProcessInfo.processInfo.environment["LAB_TEST_STALE_PORT"].flatMap(Int.init) {
                let message=Data("\(saved.hint!)/\(target.id)/127.0.0.1:\(port)".utf8)
                let tag=SHA256.hash(data:message).map { String(format:"%02x",$0) }.joined()
                let staleService=NearbyHost(id:target.id,ip:"127.0.0.1",port:port,tag:tag)!
                next.updateNearby([staleService])
                assert(saved.candidate == staleService && saved.device == peer.device)
            }
            // Simulate unexpected loss of the device broker without invoking
            // the user-facing disconnect, which explicitly disables retries.
            saved.link.runner?.stop(graceful:true)
            try wait(c) { perf.session != before && perf.samples.count >= 2 && perf.phase == .active }
            assert(saved.link.ready && saved.link.code.isEmpty && !perf.session.isEmpty)
            assert(saved.device == peer.device)
            print("PASS stale discovery fallback")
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
