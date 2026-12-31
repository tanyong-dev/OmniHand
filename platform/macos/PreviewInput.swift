import SwiftUI

// AppKit reports either wheel lines or precise pixel deltas. Give a short
// gesture one notch, then keep the remainder for continuous scrolling.
struct PreviewScroll {
    private var remainder: CGFloat = 0
    private var last: TimeInterval?
    private var direction: CGFloat = 0
    mutating func ticks(delta: CGFloat, precise: Bool, time: TimeInterval,
                        began: Bool, limit: Int) -> Int {
        if began { self = Self() }
        guard delta.isFinite, delta != 0 else { return 0 }
        let sign: CGFloat = delta > 0 ? 1 : -1
        let fresh = direction != sign || time - (last ?? time) > 0.25
        if fresh { remainder = 0 }
        last = time
        direction = sign
        remainder += abs(delta) / (precise ? 24 : 1)
        let whole = max(fresh ? 1 : 0, remainder.rounded(.down))
        remainder = max(0, remainder - whole)
        return Int(sign * min(CGFloat(limit), whole))
    }
    mutating func ticks(_ event: NSEvent, limit: Int) -> Int {
        ticks(delta:event.scrollingDeltaY, precise:event.hasPreciseScrollingDeltas,
              time:event.timestamp, began:event.phase.contains(.began), limit:limit)
    }
}

// A gesture belongs to exactly one running preview, even if the same app reconnects.
struct PreviewTarget: Equatable {
    let session: String
    private let run: String?
    private let token: String
    private let stream: UUID

    init?(_ channel: Channel) {
        guard channel.feature == .window, channel.phase == .active, (channel.click || channel.desktopControl),
              channel.runID != "desktop", channel.accepts(channel.runID),
              !channel.session.isEmpty, channel.shot == nil,
              let peer = channel.owner, !peer.legacy, peer.link.ready,
              peer.live.runner != nil, let currentStream = peer.live.liveFrameStream,
              peer.live.position == nil, !peer.live.seeking, !peer.live.playing else { return nil }
        session = channel.session
        run = channel.runID
        token = peer.link.token
        stream = currentStream
    }
}

struct PreviewGesture {
    enum Action {
        case click, doubleClick, rightClick, drag(CGPoint), scroll(Int)
    }
    let image: CGImage
    let time: Date
    let start: CGPoint
    let action: Action

    // Normalized, top-left coordinates. Never clamp a release outside the window.
    static func point(_ p: CGPoint, in size: CGSize) -> CGPoint? {
        guard p.x >= 0, p.y >= 0, p.x < size.width, p.y < size.height else { return nil }
        return CGPoint(x:p.x / size.width, y:p.y / size.height)
    }

    // Compare small neighborhoods, since the video is lossy and the PNG may have a
    // different resolution. Windows still validates focus, geometry and the PNG.
    private func patch(_ source: CGImage, _ point: CGPoint) -> [UInt8]? {
        let w = CGFloat(source.width), h = CGFloat(source.height)
        let radius = max(w,h) / 96
        let area = CGRect(x:point.x*w-radius, y:point.y*h-radius, width:2*radius, height:2*radius)
            .intersection(CGRect(x:0,y:0,width:w,height:h))
        guard let crop = source.cropping(to:area.integral),
              let ctx = CGContext(data:nil,width:8,height:8,bitsPerComponent:8,bytesPerRow:32,
                                  space:CGColorSpaceCreateDeviceRGB(),bitmapInfo:CGImageAlphaInfo.noneSkipLast.rawValue),
              let data = ctx.data else { return nil }
        ctx.interpolationQuality = .high
        ctx.draw(crop,in:CGRect(x:0,y:0,width:8,height:8))
        return Array(UnsafeBufferPointer(start:data.assumingMemoryBound(to:UInt8.self),count:256))
    }

    func payload(for shot: Shot) throws -> Data {
        let w = CGFloat(shot.meta.width), h = CGFloat(shot.meta.height)
        guard let png = NSBitmapImageRep(data:shot.data)?.cgImage,
              png.width == shot.meta.width, png.height == shot.meta.height,
              abs(CGFloat(image.width) * h / (CGFloat(image.height) * w) - 1) <= 0.012 else {
            throw LabError("窗口尺寸已改变，请重新操作")
        }
        func map(_ point: CGPoint) throws -> (Int,Int) {
            guard (0..<1).contains(point.x), (0..<1).contains(point.y),
                  let a = patch(image,point), let b = patch(png,point) else { throw LabError("无法核对操作位置") }
            var sum = 0, center = 0
            for i in 0..<64 {
                var delta = 0
                for j in 0..<3 { delta += abs(Int(a[i*4+j]) - Int(b[i*4+j])) }
                sum += delta
                if (3...4).contains(i%8) && (3...4).contains(i/8) { center += delta }
            }
            guard sum <= 64*3*24, center <= 4*3*40 else { throw LabError("操作位置画面已变，请重新操作") }
            return (Int(point.x*w), Int(point.y*h))
        }
        let (x,y) = try map(start)
        var fields: [String:Any] = ["x":x, "y":y]
        switch action {
        case .click: fields["kind"] = "click"
        case .doubleClick: fields["kind"] = "double_click"
        case .rightClick: fields["kind"] = "right_click"
        case .drag(let end):
            let (dx,dy) = try map(end)
            fields["kind"] = "drag"; fields["to_x"] = dx; fields["to_y"] = dy
        case .scroll(let ticks):
            fields["kind"] = "scroll"; fields["ticks"] = ticks
        }
        return try JSONSerialization.data(withJSONObject:["frame":shot.meta.frame, "action":fields])
    }
}

extension Channel {
    // Only a fresh, single-use capture can authorize input. It never replaces the
    // displayed image or stops the recording, and a failed action is never retried.
    @MainActor func liveInput(_ gesture: PreviewGesture, target: PreviewTarget,
                              visible: @escaping @MainActor () -> Bool) {
        guard !desktop, !pending, target == PreviewTarget(self), visible() else { return }
        guard abs(gesture.time.timeIntervalSinceNow) < 3 else { error = "预览已过期，请等待新画面"; return }
        pending = true; error = ""; note = "正在操作…"
        Task {
            defer {
                if session == target.session && phase == .active { pending = false; note = click ? "可操作" : "只读窗口" }
            }
            do {
                let data = try await Task.detached(priority:.userInitiated) {
                    try gesture.payload(for:Shot.capture(target.session))
                }.value
                guard target == PreviewTarget(self), visible() else { return }
                guard abs(gesture.time.timeIntervalSinceNow) < 3 else { throw LabError("预览已过期，请重新操作") }
                _ = try await Task.detached(priority:.userInitiated) {
                    try Runner.query(["input",target.session],input:data)
                }.value
            } catch {
                if target == PreviewTarget(self) { self.error = error.localizedDescription }
            }
        }
    }
}

struct PreviewInput: NSViewRepresentable {
    let channel: Channel
    let target: PreviewTarget
    let image: NSImage
    let time: Date

    func makeNSView(context: Context) -> Surface { Surface() }
    func updateNSView(_ view: Surface, context: Context) {
        if view.preview?.target != target { view.cancel() }
        view.preview = self
    }
    static func dismantleNSView(_ view: Surface, coordinator: ()) {
        view.cancel()
        view.preview = nil
    }

    final class Surface: NSView {
        var preview: PreviewInput?
        override var isFlipped: Bool { true }
        private struct Press {
            let preview: PreviewInput
            let size: CGSize
            let origin: CGPoint
            let start: CGPoint
            let secondary: Bool
            let twice: Bool
        }
        private var down: Press?
        private var single: DispatchWorkItem?
        private var scroll = PreviewScroll()
        private var pressedAt: TimeInterval = 0
        private var marker: CGPoint? { didSet { needsDisplay = true } }

        func cancel() {
            single?.cancel(); single = nil
            down = nil; marker = nil; scroll = PreviewScroll()
        }
        override func viewWillMove(toWindow newWindow: NSWindow?) {
            if newWindow == nil { cancel() }
            super.viewWillMove(toWindow:newWindow)
        }
        override func draw(_ dirtyRect: NSRect) {
            guard let marker else { return }
            let circle = NSBezierPath(ovalIn:NSRect(x:marker.x-8,y:marker.y-8,width:16,height:16))
            NSColor.controlAccentColor.withAlphaComponent(0.6).setFill(); circle.fill()
            NSColor.white.setStroke(); circle.lineWidth = 1.5; circle.stroke()
        }
        private func press(_ event: NSEvent, secondary: Bool) {
            let twice = !secondary && event.clickCount == 2 && single != nil
            // Do not silently replace the first click with a different action.
            if single != nil && !twice { return }
            cancel()
            let origin = convert(event.locationInWindow,from:nil)
            guard let preview, !preview.channel.pending, window?.isKeyWindow == true,
                  let start = PreviewGesture.point(origin,in:bounds.size) else { return }
            down = Press(preview:preview,size:bounds.size,origin:origin,start:start,secondary:secondary,twice:twice)
            pressedAt = event.timestamp
            marker = origin
        }
        override func mouseDown(with event: NSEvent) { press(event,secondary:event.modifierFlags.contains(.control)) }
        override func rightMouseDown(with event: NSEvent) { press(event,secondary:true) }
        override func mouseDragged(with event: NSEvent) {
            if down != nil { marker = convert(event.locationInWindow,from:nil) }
        }
        override func rightMouseUp(with event: NSEvent) { mouseUp(with:event) }
        override func mouseUp(with event: NSEvent) {
            let point = convert(event.locationInWindow,from:nil)
            guard let p = down else { return }
            defer { down = nil }
            guard p.size == bounds.size,
                  let end = PreviewGesture.point(point,in:p.size) else { cancel(); return }
            if hypot(point.x-p.origin.x,point.y-p.origin.y) >= 4 {
                if p.secondary { cancel(); return }
                send(p,.drag(end))
            } else if p.secondary { send(p,.rightClick) }
            else if p.twice { send(p,.doubleClick) }
            else {
                // Let macOS distinguish a double click; never send an extra single.
                let work = DispatchWorkItem { [weak self] in
                    self?.single = nil
                    self?.send(p,.click)
                }
                single = work
                let delay = max(0, NSEvent.doubleClickInterval - (event.timestamp - pressedAt))
                DispatchQueue.main.asyncAfter(deadline:.now()+delay,execute:work)
            }
        }
        override func scrollWheel(with event: NSEvent) {
            let origin = convert(event.locationInWindow,from:nil)
            guard !event.modifierFlags.contains(.option), let preview,
                  let start = PreviewGesture.point(origin,in:bounds.size) else {
                super.scrollWheel(with:event); return
            }
            guard window?.isKeyWindow == true, down == nil, single == nil, !preview.channel.pending,
                  event.momentumPhase.isEmpty else { return }
            let ticks = scroll.ticks(event,limit:3)
            guard ticks != 0 else { return }
            send(Press(preview:preview,size:bounds.size,origin:origin,start:start,secondary:false,twice:false),.scroll(ticks))
        }
        private func send(_ press: Press, _ action: PreviewGesture.Action) {
            marker = nil
            let frame = press.preview
            guard let image = frame.image.cgImage(forProposedRect:nil,context:nil,hints:nil) else { return }
            let gesture = PreviewGesture(image:image,time:frame.time,start:press.start,action:action)
            frame.channel.liveInput(gesture,target:frame.target) { [weak self] in
                guard let self else { return false }
                return self.window?.isKeyWindow == true && self.preview?.target == frame.target && self.bounds.size == press.size
            }
        }
    }
}

// Only the live desktop creates this surface. App previews retain their
// frame-bound input channel. No system-wide event monitors are installed.
struct DesktopInput: NSViewRepresentable {
    let channel: Channel
    let target: PreviewTarget
    let time: Date
    func makeNSView(context: Context) -> Surface { Surface() }
    func updateNSView(_ view: Surface, context: Context) {
        if view.preview?.target != target { view.close() }
        view.preview = self
    }
    static func dismantleNSView(_ view: Surface, coordinator: ()) {
        view.close()
        view.preview = nil
    }

    // One local worker for the visible preview. Only the latest unacknowledged
    // motion matters. Button boundaries are ordered and never replayed.
    final class Worker {
        private let task = Process()
        private let input = Pipe(), output = Pipe()
        init(session: String) throws {
            task.executableURL = Runner.executable
            task.arguments = ["desktop-pointer",session]
            task.standardInput = input
            task.standardOutput = output
            task.standardError = FileHandle.nullDevice
            try task.run()
        }
        func exchange(_ data: Data) throws -> Bool {
            try input.fileHandleForWriting.write(contentsOf:data)
            guard let ack = try output.fileHandleForReading.read(upToCount:1)?.first else {
                throw LabError("控制已中断")
            }
            return ack == 49
        }
        deinit { try? input.fileHandleForWriting.close() }
    }
    final class Surface: NSView, NSTextInputClient {
        // Only this view's first-responder chain handles typing. An explicit
        // click arms it again after a focus change or stream replacement.
        private var armed = false
        private var anchor = CGPoint.zero
        private var marked = ""
        private var selection = NSRange(location:0,length:0)
        override var acceptsFirstResponder: Bool { true }
        override func resignFirstResponder() -> Bool {
            close()
            return super.resignFirstResponder()
        }
        private var canType: Bool {
            armed && ready && window?.firstResponder === self && held == nil && !dragging
        }
        private func disarm() {
            armed = false
            if hasMarkedText() { unmarkText(); inputContext?.discardMarkedText() }
        }
        private func keystroke(_ vk:Int, _ mods:Int) {
            guard canType else {return}
            send("key",.zero,keyboard:["vk":vk,"mods":mods])
        }
        private static let special:[UInt16:Int] = [
            36:13,76:13,48:9,51:8,117:46,53:27,123:37,124:39,125:40,126:38,
            115:36,119:35,116:33,121:34,114:45,
            122:112,120:113,99:114,118:115,96:116,97:117,98:118,100:119,101:120,109:121,103:122,111:123
        ]
        private static let punctuation:[UInt16:Int] = [
            49:32,41:186,24:187,43:188,27:189,47:190,44:191,50:192,33:219,42:220,30:221,39:222
        ]
        private func shortcut(_ event:NSEvent) -> Bool {
            guard canType, !hasMarkedText() else { return false }
            let flags=event.modifierFlags
            var mods=flags.contains(.shift) ? 1 : 0
            if flags.contains(.control) || flags.contains(.command) {mods |= 2}
            if flags.contains(.option) {mods |= 4}
            let chars=event.charactersIgnoringModifiers?.uppercased() ?? ""
            if flags.contains(.command) {
                // Leave application switching, closing, hiding and quitting local.
                guard ["A","C","V","X","Z","Y","S","F","R","B","I","U","P","L"].contains(chars) else {return false}
            }
            if let vk=Self.special[event.keyCode] {
                keystroke(vk,mods)
                return true
            }
            guard mods & 6 != 0 else {return false}
            if let vk=Self.punctuation[event.keyCode] {
                keystroke(vk,mods)
                return true
            }
            guard chars.utf8.count==1,let c=chars.utf8.first,
                  (65...90).contains(c) || (48...57).contains(c) else {return false}
            keystroke(Int(c),mods)
            return true
        }
        override func performKeyEquivalent(with event:NSEvent) -> Bool {
            if event.type == .keyDown && !event.modifierFlags.intersection([.command,.control]).isEmpty && shortcut(event) {return true}
            return super.performKeyEquivalent(with:event)
        }
        override func keyDown(with event:NSEvent) {
            guard canType else {return}
            if shortcut(event) {return}
            guard event.modifierFlags.intersection([.command,.control]).isEmpty else {return}
            interpretKeyEvents([event])
        }
        override func doCommand(by selector: Selector) {
            guard !hasMarkedText() else {return}
            let keys = ["insertNewline:":13,"insertTab:":9,"deleteBackward:":8,"deleteForward:":46,
                        "moveLeft:":37,"moveRight:":39,"moveUp:":38,"moveDown:":40,"cancelOperation:":27]
            if let key=keys[NSStringFromSelector(selector)] {keystroke(key,0)}
        }
        private func plain(_ value:Any)->String {
            (value as? NSAttributedString)?.string ?? (value as? String ?? "")
        }
        func insertText(_ string:Any,replacementRange:NSRange) {
            unmarkText()
            guard canType else {return}
            let text=plain(string)
            guard !text.isEmpty else {return}
            guard text.utf16.count<=256, !text.unicodeScalars.contains(where:{$0.value<32 || (127...159).contains($0.value)}) else {
                preview?.channel.error="一次可输入最多 256 个 UTF-16 单位的单行文字"
                return
            }
            send("key",.zero,keyboard:["text":text])
        }
        func setMarkedText(_ string:Any,selectedRange:NSRange,replacementRange:NSRange) {
            guard canType else {return}
            marked=plain(string)
            selection=selectedRange
            needsDisplay=true
        }
        func hasMarkedText()->Bool {!marked.isEmpty}
        func unmarkText(){marked=""; selection=NSRange(location:0,length:0); needsDisplay=true}
        func markedRange()->NSRange {NSRange(location:hasMarkedText() ? 0 : NSNotFound,length:marked.utf16.count)}
        func selectedRange()->NSRange {selection}
        func validAttributesForMarkedText()->[NSAttributedString.Key] {[]}
        func attributedSubstring(forProposedRange range:NSRange,actualRange:NSRangePointer?)->NSAttributedString? {
            guard hasMarkedText(),range.location != NSNotFound else {return nil}
            let part=NSIntersectionRange(markedRange(),range)
            guard part.length>0 else {return nil}
            actualRange?.pointee=part
            return NSAttributedString(string:(marked as NSString).substring(with:part))
        }
        func characterIndex(for point:NSPoint)->Int {NSNotFound}
        private var imeOrigin:CGPoint {
            CGPoint(x:max(0,min(anchor.x,bounds.width-180)),y:max(0,min(anchor.y+6,bounds.height-26)))
        }
        func firstRect(forCharacterRange range:NSRange,actualRange:NSRangePointer?)->NSRect {
            let rect=convert(NSRect(origin:imeOrigin,size:CGSize(width:2,height:22)),to:nil)
            return window?.convertToScreen(rect) ?? .zero
        }
        override func draw(_ dirtyRect:NSRect) {
            guard hasMarkedText() else {return}
            let text=NSAttributedString(string:marked,attributes:[.foregroundColor:NSColor.white,.backgroundColor:NSColor.black,.font:NSFont.systemFont(ofSize:15)])
            text.draw(at:imeOrigin)
        }
        var preview: DesktopInput?
        private var tracking: NSTrackingArea?
        private var held: CGPoint?
        private var secondary = false
        private var dragging = false
        private var wheel = PreviewScroll()
        private var worker: Worker?
        private var sending = false
        private struct Event {
            let point: CGPoint
            let kind: String
            var ticks: Int
            let keyboard: [String:Any]?
            let created = ProcessInfo.processInfo.systemUptime
        }
        private var queue = [Event]()
        override var isFlipped: Bool { true }
        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            if let tracking { removeTrackingArea(tracking) }
            let area = NSTrackingArea(rect:.zero,options:[.activeInKeyWindow,.inVisibleRect,.mouseMoved],owner:self)
            addTrackingArea(area)
            tracking = area
        }
        override func viewWillMove(toWindow newWindow: NSWindow?) {
            if window != newWindow { close() }
            NotificationCenter.default.removeObserver(self,name:NSWindow.didResignKeyNotification,object:window)
            if let newWindow {
                NotificationCenter.default.addObserver(self,selector:#selector(resign),name:NSWindow.didResignKeyNotification,object:newWindow)
            }
            super.viewWillMove(toWindow:newWindow)
        }
        @objc private func resign() { close() }
        func close() {
            disarm()
            held = nil; dragging = false; wheel = PreviewScroll(); queue.removeAll()
            worker = nil; sending = false
        }
        private var ready: Bool {
            guard let preview, window?.isKeyWindow == true, preview.channel.desktopControl,
                  PreviewTarget(preview.channel) == preview.target, !preview.channel.pending else { return false }
            return abs(preview.time.timeIntervalSinceNow) < 2
        }
        private func point(_ event: NSEvent) -> CGPoint? {
            guard ready else { return nil }
            return PreviewGesture.point(convert(event.locationInWindow,from:nil),in:bounds.size)
        }
        private func send(_ kind:String, _ p:CGPoint, ticks:Int=0, keyboard:[String:Any]?=nil) {
            guard ready else { close(); return }
            if (kind=="move" || kind=="drag") && queue.last?.kind == kind { queue.removeLast() }
            // A trackpad can outpace acknowledgements. Merge only adjacent
            // notches over the same point, never across clicks or keys.
            if kind == "wheel", let last = queue.last, last.kind == kind,
               last.point == p, last.ticks.signum() == ticks.signum() {
                queue[queue.count-1].ticks = max(-12,min(12,last.ticks + ticks))
                return
            }
            guard queue.count < 12 else { close(); return }
            queue.append(Event(point:p,kind:kind,ticks:ticks,keyboard:keyboard))
            pump()
        }
        private func pump() {
            guard !sending, !queue.isEmpty, let preview else { return }
            let event = queue.removeFirst()
            guard ready, event.keyboard == nil || (armed && window?.firstResponder === self),
                  ProcessInfo.processInfo.systemUptime-event.created < 0.6 else { close(); return }
            do {
                if worker == nil { worker = try Worker(session:preview.target.session) }
                guard let worker else { return }
                var payload:[String:Any] = event.keyboard ?? ["x":Int(event.point.x*65536), "y":Int(event.point.y*65536), "action":event.kind]
                if event.kind == "wheel" { payload["action"] = ["wheel":event.ticks] }
                let data = try JSONSerialization.data(withJSONObject:payload) + Data([10])
                sending = true
                DispatchQueue.global(qos:.userInteractive).async { [weak self] in
                    let result = Result { try worker.exchange(data) }
                    DispatchQueue.main.async { [weak self] in
                        guard let self, self.worker === worker else { return }
                        self.sending = false
                        do {
                            if try result.get() {
                                if event.kind != "move" { preview.channel.error = "" }
                            } else if event.kind != "move" {
                                preview.channel.error = "此处无法操作"
                                self.close()
                                return
                            }
                            self.pump()
                        } catch { self.close(); preview.channel.error = "控制已断开，请重新连接桌面" }
                    }
                }
            } catch { close(); preview.channel.error = error.localizedDescription }
        }
        override func mouseMoved(with event:NSEvent) {
            if held==nil, let p=point(event) { send("move",p) }
        }
        override func mouseDown(with event:NSEvent) {
            disarm()
            held=point(event); dragging=false
            if held != nil { _ = window?.makeFirstResponder(self) }
            secondary=event.modifierFlags.contains(.control)
        }
        override func rightMouseDown(with event:NSEvent) { mouseDown(with:event); secondary=true }
        override func mouseDragged(with event:NSEvent) {
            guard let held, !secondary else { return }
            guard let p=point(event) else { cancelDrag(); return }
            if !dragging {
                guard hypot((p.x-held.x)*bounds.width,(p.y-held.y)*bounds.height)>2 else {return}
                dragging=true; send("begin",held)
            }
            send("drag",p)
        }
        private func cancelDrag() {
            if dragging && ready { send("cancel",.zero) }
            held=nil; dragging=false
        }
        override func mouseUp(with event:NSEvent) {
            guard held != nil,let p=point(event) else { cancelDrag(); return }
            anchor=convert(event.locationInWindow,from:nil)
            armed = window?.firstResponder === self
            send(dragging ? "end" : secondary ? "right" : "click",p)
            held=nil; dragging=false
        }
        override func rightMouseUp(with event:NSEvent) { mouseUp(with:event) }
        override func scrollWheel(with event:NSEvent) {
            guard window?.isKeyWindow == true else {return}
            guard !event.modifierFlags.contains(.option),held==nil,let p=point(event) else {
                super.scrollWheel(with:event);return
            }
            let ticks = wheel.ticks(event,limit:6)
            if ticks != 0 { send("wheel",p,ticks:ticks) }
        }
    }
}
