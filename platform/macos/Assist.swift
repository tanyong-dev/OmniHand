import Carbon.HIToolbox
import SwiftUI
import ScreenCaptureKit
import ApplicationServices

enum PasswordMode: String, CaseIterable {
    case timed, daily, fixed, security
    var label: String {
        switch self {
        case .timed: "每 10 分钟刷新"
        case .daily: "每 24 小时刷新"
        case .fixed: "保持不变"
        case .security: "自定义安全密码"
        }
    }
}

@MainActor @Observable final class Assist {
    var runner: Runner?
    var hosting = false
    var active = false
    private(set) var authorizing = false
    private(set) var paused = UserDefaults.standard.bool(forKey:"desktopPaused")
    var policy = PasswordMode(rawValue:UserDefaults.standard.string(forKey:"desktopPasswordPolicy") ?? "") ?? .timed
    private var retry: Task<Void,Never>?
    var canDial: Bool { !active && !authorizing && (runner == nil || hosting) }

    func launch() async {
        let cached = await Task.detached {
            (try? Runner.query(["desktop-id"])).map {String(decoding:$0,as:UTF8.self).trimmingCharacters(in:.whitespacesAndNewlines)}
        }.value
        guard !Task.isCancelled else {return}
        if let cached, DeviceLogin.validNumber(cached), number.isEmpty {number=DeviceLogin.formatted(cached)}
        if paused {note="已暂停接入"} else {listen()}
    }
    func listen(password:String="", refresh:Bool=false) {
        guard !paused, canDial, !viewing else {return}
        stop()
        start(password:password,policy:policy,refresh:refresh)
    }
    func change(_ mode:PasswordMode) {
        guard canDial, mode != policy else {return}
        policy=mode
        UserDefaults.standard.set(mode.rawValue,forKey:"desktopPasswordPolicy")
        listen()
    }
    func togglePause() {
        guard hosting || runner == nil else {return}
        paused.toggle()
        UserDefaults.standard.set(paused,forKey:"desktopPaused")
        stop("已暂停接入")
        if !paused {listen()}
    }
    func disconnect() {
        stop("已断开连接")
        listen()
    }
    func closeViewer() {
        guard !hosting else {return}
        viewing=false
        disconnect()
    }
    private func failed(_ reason:String) {
        let restore=hosting && !paused
        stop(reason)
        guard restore, !reason.contains("安全密码") else {return}
        retry=Task { [weak self] in
            try? await Task.sleep(for:.seconds(5))
            guard !Task.isCancelled else {return}
            self?.listen()
        }
    }
    var number = ""
    var code = ""
    var note = ""
    var image: NSImage?
    var events = [[String:Any]]()
    var viewing = false
    var recent = [String]()
    var pendingID = ""
    private var historyRevision = 0
    func reloadRecent() async {
        historyRevision += 1
        let revision = historyRevision
        let ids = await Task.detached {
            guard let data = try? Runner.query(["desktop-recent"]),
                  let list = try? JSONDecoder().decode([Int].self, from: data) else { return [String]() }
            return list.map(String.init).filter(DeviceLogin.validNumber)
        }.value
        if revision == historyRevision { recent = ids }
    }
    func forget(_ target: String) async -> Bool {
        guard DeviceLogin.validNumber(target), canDial else { return false }
        let ok = await Task.detached { (try? Runner.query(["desktop-forget",target])) != nil }.value
        if ok { await reloadRecent() }
        return ok
    }
    var connected: Bool { active && hosting }
    private var display: SCDisplay?
    private var timer: Task<Void,Never>?
    private var panel: NSPanel?
    private var bounds = CGRect.zero

    func stop(_ reason:String = "") {
        retry?.cancel(); retry=nil
        timer?.cancel()
        timer=nil
        let previous=runner
        runner=nil
        previous?.stop(graceful:false)
        active=false; authorizing=false; hosting=false
        image=nil; code=""; events.removeAll()
        display=nil; note=reason
        panel?.orderOut(nil); panel=nil
    }
    func start(number id: String = "", password: String, policy: PasswordMode = .timed, refresh: Bool = false) {
        let host=id.isEmpty
        if !host && canDial {stop()}
        guard runner == nil else { return }
        guard host || DeviceLogin.validNumber(id) else { note="请输入 9 位设备 ID"; return }
        let options:[String:Any]=["number":Int(id) ?? 0,"password":password,"policy":policy.rawValue,"refresh":refresh]
        guard let data=try? JSONSerialization.data(withJSONObject:options) else {return}
        let job=Runner()
        runner=job;hosting=host;note=host ? "正在获取本机 ID…" : "正在连接…"
        do {
            try job.start(["attended-desktop"],password:String(decoding:data,as:UTF8.self),line:{ [weak self, weak job] err,lines in
                guard let self,let job,self.runner === job else{return}
                for line in lines where !line.isEmpty {
                    if err { self.note=String(line.replacingOccurrences(of:"Error: ",with:"").prefix(100));continue }
                    guard let msg=try? JSONSerialization.jsonObject(with:Data(line.utf8)) as? [String:Any] else {self.failed("连接数据无效");return}
                    self.receive(msg,job)
                }
            },end:{ [weak self, weak job] status in
                guard let self, let job,self.runner === job else{return}
                let reason = self.active || status == 0 ? "连接已断开" : self.note
                self.failed(reason)
            })
        } catch {failed("无法启动连接服务")}
    }
    private func receive(_ msg:[String:Any],_ job:Runner) {
        if let n=msg["number"] as? Int,hosting {
            if n != 0 {number=DeviceLogin.formatted(String(n))}
            code=msg["code"] as? String ?? ""
            note=msg["online"] as? Bool == true ? "在线 · 凭密码接入" : "正在连接协调服务…"
        } else if msg["approve"] != nil && hosting {
            guard !paused, !active, !authorizing else {return}
            authorizing=true
            code=""
            note="正在检查系统权限…"
            timer=Task { [weak self] in
                try? await Task.sleep(for:.seconds(20))
                if !Task.isCancelled {self?.failed("接入超时")}
            }
            openDesktop()
        } else if let input=msg["events"] as? [[String:Any]],hosting,active {
            Task { await self.capture(input,job) }
        } else if msg["waiting"] != nil {
            note="正在建立远程桌面…"
        } else if !hosting,let encoded=msg["image"] as? String, let data=Data(base64Encoded:encoded),
                  let source=CGImageSourceCreateWithData(data as CFData,nil),
                  let info=CGImageSourceCopyPropertiesAtIndex(source,0,nil) as? [String:Any],
                  let width=info[kCGImagePropertyPixelWidth as String] as? Int,
                  let height=info[kCGImagePropertyPixelHeight as String] as? Int,
                  (1...1920).contains(width),(1...1920).contains(height),
                  let cg=CGImageSourceCreateImageAtIndex(source,0,nil) {
            if !active { Task { await self.reloadRecent() } }
            active=true;note=msg["remembered"] as? Bool == false ? "已连接，未能保存密码" : "已连接 · 远程桌面"
            image=NSImage(cgImage:cg,size:NSSize(width:width,height:height))
            let batch=events;events.removeAll()
            if let data=try? JSONSerialization.data(withJSONObject:batch) {
                job.sendDesktop(String(decoding:data,as:UTF8.self))
            }
        } else { failed("无法读取画面") }
    }
    private func openDesktop() {
        guard hosting, !paused, authorizing, let job=runner else{return}
        guard CGPreflightScreenCaptureAccess(), AXIsProcessTrusted() else {
            failed("请为本机授权录屏和辅助功能");return
        }
        Task {
            do {
                let content=try await SCShareableContent.excludingDesktopWindows(false,onScreenWindowsOnly:true)
                guard self.runner === job, !paused, authorizing else{return}
                guard let main=content.displays.first(where:{$0.displayID==CGMainDisplayID()}) else{failed("未找到主显示器");return}
                display=main; bounds=CGDisplayBounds(main.displayID)
                timer?.cancel();authorizing=false;active=true;note="被控制中"
                showStopPanel()
                job.sendDesktop("allow")
            } catch { if runner === job {failed("无法共享主显示器")} }
        }
    }
    private func showStopPanel() {
        let panel=NSPanel(contentRect:NSRect(x:0,y:0,width:264,height:50),styleMask:[.nonactivatingPanel,.borderless],backing:.buffered,defer:false)
        panel.level = .floating
        panel.hidesOnDeactivate=false; panel.isMovableByWindowBackground=true
        panel.collectionBehavior=[.canJoinAllSpaces,.fullScreenAuxiliary]
        panel.backgroundColor = .clear; panel.isOpaque=false
        panel.contentView=NSHostingView(rootView:HStack(spacing:18){
            Label("被控制中",systemImage:"display").font(.headline)
            Button("断开连接"){[weak self] in self?.disconnect()}.buttonStyle(.borderedProminent).tint(.red)
        }.frame(width:264,height:50).background(.regularMaterial,in:RoundedRectangle(cornerRadius:14)))
        if let frame=NSScreen.screens.first?.visibleFrame {
            panel.setFrameTopLeftPoint(NSPoint(x:frame.midX-132,y:frame.maxY-12))
        }
        panel.orderFrontRegardless(); self.panel=panel
    }
    private func capture(_ events:[[String:Any]],_ job:Runner) async {
        guard runner === job, connected, let display else{return}
        guard CGMainDisplayID()==display.displayID,CGDisplayBounds(display.displayID)==bounds,
              CGPreflightScreenCaptureAccess(),AXIsProcessTrusted(),
              let session=CGSessionCopyCurrentDictionary() as? [String:Any],
              session["CGSSessionScreenIsLocked"] as? Bool != true,
              session[kCGSessionOnConsoleKey as String] as? Bool == true else {failed("桌面或权限已变化");return}
        for event in events {apply(event)}
        let cfg=SCStreamConfiguration()
        let scale=min(1,1440/max(bounds.width,bounds.height))
        cfg.width=max(1,Int(bounds.width*scale));cfg.height=max(1,Int(bounds.height*scale))
        cfg.showsCursor=true
        let filter=SCContentFilter(display:display,excludingWindows:[])
        do {
            let cg=try await SCScreenshotManager.captureImage(contentFilter:filter,configuration:cfg)
            guard self.runner === job, self.connected else{return}
            guard let jpeg=NSBitmapImageRep(cgImage:cg).representation(using:.jpeg,properties:[.compressionFactor:0.68]) else{failed("画面编码失败");return}
            job.sendDesktop(jpeg.base64EncodedString())
        } catch { if runner === job {failed("画面采集已停止")} }
    }
    private func apply(_ e:[String:Any]) {
        guard let kind=e["kind"] as? String else{return}
        func point(_ prefix:String="")->CGPoint? {
            guard let x=e[prefix+"x"] as? Int, let y=e[prefix+"y"] as? Int else{return nil}
            let p=CGPoint(x:bounds.minX+bounds.width*CGFloat(x)/65536,y:bounds.minY+bounds.height*CGFloat(y)/65536)
            let appPoint=NSPoint(x:p.x,y:bounds.height-p.y)
            guard !NSApp.windows.contains(where:{$0.isVisible && $0.frame.contains(appPoint)}) else{return nil}
            return p
        }
        func mouse(_ t:CGEventType,_ p:CGPoint,_ b:CGMouseButton = .left){
            CGEvent(mouseEventSource:nil,mouseType:t,mouseCursorPosition:p,mouseButton:b)?.post(tap:.cghidEventTap)
        }
        if kind=="text" || kind=="key" {
            guard !NSApp.isActive, !IsSecureEventInputEnabled() else{return}
            let vk=e["vk"] as? Int ?? 0
            let map:[Int:CGKeyCode]=[8:51,9:48,13:36,27:53,32:49,33:116,34:121,35:119,36:115,37:123,38:126,39:124,40:125,46:117,65:0,66:11,67:8,68:2,69:14,70:3,71:5,72:4,73:34,74:38,75:40,76:37,77:46,78:45,79:31,80:35,81:12,82:15,83:1,84:17,85:32,86:9,87:13,88:7,89:16,90:6,112:122,113:120,114:99,115:118,116:96,117:97,118:98,119:100,120:101,121:109,122:103,123:111]
            guard kind=="text" || map[vk] != nil else{return}
            let mods=e["mods"] as? Int ?? 0
            var flags=CGEventFlags()
            if mods&1 != 0 {flags.insert(.maskShift)}
            if mods&2 != 0 {flags.insert(.maskCommand)}
            if mods&4 != 0 {flags.insert(.maskAlternate)}
            for down in [true,false] {
                let event=CGEvent(keyboardEventSource:nil,virtualKey:map[vk] ?? 0,keyDown:down)
                event?.flags=flags
                if let text=e["text"] as? String {
                    let units=Array(text.utf16)
                    event?.keyboardSetUnicodeString(stringLength:units.count,unicodeString:units)
                }
                event?.post(tap:.cghidEventTap)
            }
            return
        }
        guard let p=point() else{return}
        switch kind {
        case "click":mouse(.leftMouseDown,p);mouse(.leftMouseUp,p)
        case "right":mouse(.rightMouseDown,p,.right);mouse(.rightMouseUp,p,.right)
        case "move":mouse(.mouseMoved,p)
        case "wheel":
            let scroll=CGEvent(scrollWheelEvent2Source:nil,units:.line,wheelCount:1,wheel1:Int32(e["delta"] as? Int ?? 0)/40,wheel2:0,wheel3:0)
            scroll?.location=p;scroll?.post(tap:.cghidEventTap)
        case "drag":
            guard let end=point("to_") else{return}
            mouse(.leftMouseDown,p);mouse(.leftMouseDragged,end);mouse(.leftMouseUp,end)
        default:break
        }
    }
}


struct DesktopCopyButton: View {
    let value: String
    let password: Bool
    @State private var feedback = ""
    @State private var generation = 0

    static func copy(_ text: String, password: Bool, to board: NSPasteboard) -> Bool {
        let value = password ? text : text.replacingOccurrences(of: " ", with: "")
        guard password ? DeviceLogin.validPassword(value) : DeviceLogin.validNumber(value) else { return false }
        let item = NSPasteboardItem()
        if password {
            guard item.setData(Data(), forType: .init("org.nspasteboard.ConcealedType")),
                  item.setData(Data(), forType: .init("org.nspasteboard.TransientType")) else { return false }
        }
        guard item.setString(value, forType: .string) else { return false }
        board.clearContents()
        guard board.writeObjects([item]) else { return false }
        if password {
            let revision = board.changeCount
            DispatchQueue.main.asyncAfter(deadline: .now() + 60) {
                if board.changeCount == revision { board.clearContents() }
            }
        }
        return true
    }

    var body: some View {
        Button {
            feedback = Self.copy(value, password: password, to: .general) ? "已复制" : "复制失败"
            generation += 1
        } label: {
            Label(feedback.isEmpty ? "复制" : feedback, systemImage: feedback == "已复制" ? "checkmark" : "doc.on.doc")
                .frame(minWidth: 64)
        }
        .help(password ? "复制随机密码" : "复制本机 ID")
        .accessibilityLabel(password ? "复制随机密码" : "复制本机 ID")
        .disabled(value.isEmpty)
        .task(id: generation) {
            guard generation > 0 else { return }
            try? await Task.sleep(for: .milliseconds(1600))
            if !Task.isCancelled { feedback = "" }
        }
        .onChange(of: value) { feedback = "" }
    }
}

struct SharingCard:View {
    @Bindable var assist:Assist
    @State private var password=""
    @State private var reveal=false
    @State private var needsScreen=false
    @State private var needsInput=false
    private func checkAccess() {
        needsScreen = !CGPreflightScreenCaptureAccess()
        needsInput = !AXIsProcessTrusted()
    }
    var body:some View {
        VStack(alignment:.leading,spacing:12) {
            HStack {
                Label("允许远程控制",systemImage:"display").font(.headline)
                if !assist.viewing {Text((needsScreen || needsInput) && assist.note.hasPrefix("在线") ? "等待系统授权" : assist.note).foregroundStyle(assist.connected ? Color.red : .secondary).lineLimit(2)}
                Spacer()
                if assist.connected {
                    Button("断开连接"){assist.disconnect()}.tint(.red)
                }
                Button(assist.paused ? "恢复接入" : "暂停接入"){assist.togglePause()}
                    .disabled(assist.viewing)
            }
            if !assist.paused && (needsScreen || needsInput) {
                HStack {
                    Text("本机需要授权").foregroundStyle(.secondary)
                    if needsScreen {Button("屏幕录制"){NSWorkspace.shared.open(URL(string:"x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")!)}}
                    if needsInput {Button("辅助功能"){NSWorkspace.shared.open(URL(string:"x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")!)}}
                    Button("定位应用"){NSWorkspace.shared.activateFileViewerSelecting([Bundle.main.bundleURL])}
                }.controlSize(.small)
            }
            HStack(spacing:14) {
                Text("本机 ID").foregroundStyle(.secondary)
                Text(assist.number.isEmpty ? "—" : assist.number).font(.title2.bold().monospacedDigit()).textSelection(.enabled)
                DesktopCopyButton(value:assist.number, password:false)
            }
            HStack(spacing:10) {
                Picker("密码",selection:Binding(get:{assist.policy},set:{password="";reveal=false;assist.change($0)})) {
                    ForEach(PasswordMode.allCases,id:\.self){Text($0.label).tag($0)}
                }.fixedSize()
                if assist.policy == .security {
                    SecureField("留空沿用已保存的安全密码",text:$password).textFieldStyle(.roundedBorder)
                    Button("保存"){
                        assist.listen(password:password)
                        password=""
                    }.disabled(password.isEmpty)
                } else {
                    Text(assist.code.isEmpty ? "—" : reveal ? assist.code : "•••• •••• •••• ••••").font(.body.monospacedDigit())
                    DesktopCopyButton(value:assist.code, password:true)
                    Button {reveal.toggle()} label:{Image(systemName:reveal ? "eye.slash":"eye")}.help("显示或隐藏密码").buttonStyle(.borderless).disabled(assist.code.isEmpty)
                    Button {assist.listen(refresh:true)} label:{Image(systemName:"arrow.clockwise")}.help("立即刷新").buttonStyle(.borderless)
                }
            }.disabled(!assist.canDial || assist.paused)
            if assist.policy == .security {
                Text("16–64 位，含大小写字母和数字，不含空格。").font(.caption).foregroundStyle(.secondary)
            }
        }.panel()
        .onAppear {checkAccess()}
        .onChange(of:assist.code){_,_ in reveal=false}
        .task(id:reveal) {
            if reveal {
                try? await Task.sleep(for:.seconds(15))
                if !Task.isCancelled {reveal=false}
            }
        }
        .onReceive(NotificationCenter.default.publisher(for:NSApplication.didResignActiveNotification)){_ in reveal=false}
        .onReceive(NotificationCenter.default.publisher(for:NSApplication.didBecomeActiveNotification)) { _ in checkAccess() }
    }
}

struct DesktopViewer:View {
    @Bindable var assist:Assist
    @Environment(\.dismiss) private var dismiss
    var body:some View {
        VStack(spacing:12) {
            HStack {
                Label(assist.note,systemImage:"display").lineLimit(2)
                Spacer()
                Button(assist.runner == nil ? "关闭" : "断开连接"){dismiss()}
            }
            ZStack {
                Color.black
                if let image=assist.image {
                    Image(nsImage:image).resizable().scaledToFit()
                        .overlay { AssistSurface(assist:assist) }
                } else if assist.runner != nil {ProgressView().colorScheme(.dark)}
            }.clipShape(RoundedRectangle(cornerRadius:12))
        }.padding(16).frame(width:840,height:540)
            .onDisappear{assist.closeViewer()}
    }
}
private struct AssistSurface:NSViewRepresentable {
    let assist:Assist
    func makeNSView(context:Context)->Surface {let s=Surface();s.assist=assist;return s}
    func updateNSView(_ view:Surface,context:Context){view.assist=assist}
    final class Surface:NSView {
        weak var assist:Assist?
        override var acceptsFirstResponder:Bool {true}
        override var isFlipped:Bool {true}
        private var origin:CGPoint?
        private func point(_ e:NSEvent)->CGPoint? {
            let p=convert(e.locationInWindow,from:nil)
            guard bounds.contains(p) else{return nil}
            return CGPoint(x:floor(p.x*65536/bounds.width),y:floor(p.y*65536/bounds.height))
        }
        func send(_ event:[String:Any]){
            guard let assist,assist.active,assist.events.count<16 else{return}
            assist.events.append(event)
        }
        override func mouseDown(with e:NSEvent){window?.makeFirstResponder(self);origin=point(e)}
        override func mouseUp(with e:NSEvent){
            defer{origin=nil}
            guard let a=origin, let b=point(e) else{return}
            if abs(a.x-b.x)+abs(a.y-b.y)>220 {
                send(["kind":"drag","x":Int(a.x),"y":Int(a.y),"to_x":Int(b.x),"to_y":Int(b.y)])
            } else {send(["kind":"click","x":Int(a.x),"y":Int(a.y)])}
        }
        override func rightMouseDown(with e:NSEvent){
            if let p=point(e){send(["kind":"right","x":Int(p.x),"y":Int(p.y)])}
        }
        override func scrollWheel(with e:NSEvent){
            if let p=point(e),e.scrollingDeltaY != 0{send(["kind":"wheel","x":Int(p.x),"y":Int(p.y),"delta":e.scrollingDeltaY>0 ? 120 : -120])}
        }
        override func keyDown(with e:NSEvent){
            if let vk=[36:13,48:9,51:8,53:27,123:37,124:39,125:40,126:38,117:46][Int(e.keyCode)] {
                send(["kind":"key","vk":vk,"mods":0])
            } else if let text=e.characters,!text.isEmpty,text.utf8.count<=128,!text.unicodeScalars.contains(where:CharacterSet.controlCharacters.contains) {
                send(["kind":"text","text":text])
            }
        }
    }
}
