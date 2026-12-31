import SwiftUI
import UniformTypeIdentifiers

struct Connection: View {
    @Bindable var peer: Peer
    @Bindable var channel: Channel
    @State private var copied = false
    private var windows: String {
        let addr = peer.device.address(channel.feature)
        let base = ".\\device-agent.exe "
        switch channel.feature {
        case .performance: return base + "session " + addr
        case .window: return base + "window " + addr + (channel.click ? " --click" : "")
        case .package: return base + "receive " + addr + " D:\\Lab"
        case .logs: return base + "logs " + addr + " D:\\Lab app.log" + (channel.archive == nil ? "" : " --on-error")
        }
    }

    var body: some View {
        VStack(alignment: .leading,spacing: 14) {
            HStack {
                Text(channel.busy ? channel.note : "Windows 端").font(.headline)
                if !channel.busy && !channel.note.isEmpty {
                    Text(channel.note).foregroundStyle(.secondary)
                }
                Spacer()
                if channel.phase == .opening || channel.phase == .waiting || channel.pending {
                    ProgressView().controlSize(.small)
                }
                if channel.busy {
                    Button(channel.phase == .active ? "断开" : "取消") { channel.stop() }.disabled(channel.phase == .stopping)
                } else {
                    Button(channel.feature.action) { channel.start(peer) }.buttonStyle(.borderedProminent)
                        .disabled(channel.feature == .package && channel.file == nil)
                }
            }.controlSize(.large)
            if !channel.busy {
                if channel.feature == .window {
                    Toggle(peer.legacy ? "点击预览图时向测试窗口发送单击" : "操作测试窗口", isOn: $channel.click)
                }
                if channel.feature == .logs {
                    let win = peer.channels[Feature.window.id]
                    Toggle("异常时保存日志片段和截图（需已连接只读窗口）", isOn: Binding(get: { channel.archive != nil }, set: { enabled in
                        channel.archive = nil
                        if enabled {
                            let panel = NSOpenPanel()
                            panel.canChooseFiles = false; panel.canChooseDirectories = true
                            panel.prompt = "选择保存位置"
                            if panel.runModal() == .OK, let dir = panel.url {
                                channel.archive = .init(
                                    url: dir.appendingPathComponent("DeviceLab-\(UUID().uuidString.prefix(8))"),
                                    windowID: win.session)
                            }
                        }
                    })).disabled(channel.archive == nil && (win.phase != .active || win.click))
                }
                if !peer.link.ready {
                DisclosureGroup("高级连接设置") {
                    Text(peer.address(channel.feature)).font(.system(.callout, design: .monospaced))
                        .foregroundStyle(.secondary).textSelection(.enabled)
                    Toggle("临时连接，每次核对校验码", isOn: $peer.legacy).disabled(peer.busy)
                    VStack(alignment: .leading, spacing: 8) {
                        HStack {
                            Text(verbatim: windows).font(.system(.callout,design: .monospaced))
                                .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                            Spacer()
                            Button(copied ? "已复制" : "复制",systemImage: copied ? "checkmark" : "doc.on.doc") {
                                NSPasteboard.general.clearContents()
                                NSPasteboard.general.setString(windows, forType: .string)
                                copied = true
                                DispatchQueue.main.asyncAfter(deadline: .now()+1.5) { copied = false }
                            }.buttonStyle(.borderless)
                        }.padding(12).background(.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 9))
                        if channel.feature == .package || channel.feature == .logs {
                            Text(channel.feature == .package ? "请替换为已有的测试目录" : "请替换为实际目录与日志文件名").font(.callout).foregroundStyle(.secondary)
                        } else {
                            Text("先在测试机的 PowerShell 运行上方命令").font(.callout).foregroundStyle(.secondary)
                        }
                    }.padding(.top, 8)
                }.font(.callout)
                }
            } else if channel.phase == .pairing {
                Text(channel.code).font(.system(size: 20, weight: .semibold, design: .monospaced))
                    .lineLimit(1).minimumScaleFactor(0.72).foregroundStyle(.blue).textSelection(.enabled)
                HStack {
                    Text(peer.legacy ? "两端逐组核对后分别确认" : "请在 5 分钟内核对，配对后无需重复确认").foregroundStyle(.secondary)
                    Spacer()
                    Button(peer.legacy ? "已核对，确认连接" : "一致，信任此设备") { channel.approve() }.buttonStyle(.borderedProminent).controlSize(.large)
                }
            }
            if channel.phase == .pairing || channel.phase == .active {
                Text(channel.feature.scope + (channel.feature == .window ? (channel.click ? (peer.legacy ? " · 可单击" : " · 键鼠操作") : " · 只读") : ""))
                    .font(.callout).foregroundStyle(.secondary)
            }
            if let archive = channel.archive {
                Text("异常截图最多 3 次 · \(archive.url.path)").font(.callout).textSelection(.enabled)
                if !channel.busy && archive.windowID != peer.channels[Feature.window.id].session {
                    Text("窗口已更换，请重新勾选异常截图").foregroundStyle(.orange)
                }
            }
        }.panel()
    }
}

private func save(_ bytes: Data, name: String, type: UTType, channel: Channel) {
    let panel = NSSavePanel()
    panel.allowedContentTypes = [type]
    panel.nameFieldStringValue = name
    guard panel.runModal() == .OK, let url = panel.url else { return }
    do { try bytes.write(to: url, options: .atomic) }
    catch { channel.error = error.localizedDescription }
}

struct RemoteWindow: Decodable, Identifiable {
    let candidate, exe, title: String
    let pid: UInt32
    let foreground: Bool
    var id: String { candidate }
    var label: String { title.isEmpty ? exe : title }
}
struct RemoteWindows: Decodable {
    let count: Int
    let windows: [RemoteWindow]
}

@Observable final class LiveFeed {
    struct Frame {
        let time: Date
        let jpeg: Data
        let cpu, gpu: Double?
        let log: String?
        var video:Data? = nil
        var sync=true
        var size=CGSize.zero
        var bytes:Int {video?.count ?? jpeg.count}
    }
    // A restarted stream can retain old frames for replay. Wait for its own first image.
    private(set) var liveFrameStream: UUID?
    private(set) var picture:CGImage?
    private(set) var codec=""
    private let seekQueue=DispatchQueue(label:"DeviceLab.seek",qos:.userInitiated)
    private var seekID=UUID()
    private(set) var seeking=false
    private(set) var runner: Runner?
    private(set) var frames = [Frame]()
    private(set) var total = 0
    private(set) var rate = ""
    private var measuredFPS:Double?
    var fps:Double? {
        guard runner != nil,let frame=frames.last,frame.time.timeIntervalSinceNow > -2 else{return nil}
        return measuredFPS
    }
    var duration:Double { guard let a=frames.first,let b=frames.last else{return 0};return max(0,b.time.timeIntervalSince(a.time)) }
    var report:[String:Any] {
        var v:[String:Any]=["recording":runner != nil,"frames":frames.count,"bufferMs":Int(duration*1000),"bytes":total,"codec":codec]
        v["previewFps"]=fps
        v["lastAt"]=frames.last?.time.timeIntervalSince1970
        return v
    }
    // Snapshot only the nearest keyframe group. Decode outside the UI queue.
    func history(_ ms:Int) throws -> [Frame] {
        guard (0...30000).contains(ms),let last=frames.last,ms<=Int(duration*1000) else{throw LabError("超出已缓存的画面范围")}
        let time=last.time.addingTimeInterval(-Double(ms)/1000)
        guard let index=frames.indices.min(by:{abs(frames[$0].time.timeIntervalSince(time)) < abs(frames[$1].time.timeIntervalSince(time))}),
              let key=frames[...index].lastIndex(where:{$0.sync}) else{throw LabError("回放不可用")}
        guard abs(frames[index].time.timeIntervalSince(time)) < 0.5 else{throw LabError("该时段缺少画面")}
        return Array(frames[key...index])
    }
    static func replay(_ group:[Frame]) throws -> [String:Any] {
        guard let frame=group.last else{throw LabError("没有画面")}
        let image:CGImage
        if frame.video != nil {
            let decoder=VideoDecoder()
            var last:CGImage?
            for f in group {
                guard let packet=f.video else{throw LabError("画面不完整")}
                last=try decoder.decode(packet,size:f.size)?.image
            }
            guard let last else{throw LabError("解码失败")}
            image=last
        } else {
            guard let img=NSBitmapImageRep(data:frame.jpeg)?.cgImage else{throw LabError("解码失败")}
            image=img
        }
        let factor=min(1,960.0/Double(max(image.width,image.height)))
        let w=max(1,Int(Double(image.width)*factor)), h=max(1,Int(Double(image.height)*factor))
        guard let ctx=CGContext(data:nil,width:w,height:h,bitsPerComponent:8,bytesPerRow:0,space:CGColorSpaceCreateDeviceRGB(),bitmapInfo:CGImageAlphaInfo.noneSkipLast.rawValue) else{throw LabError("缩放失败")}
        ctx.draw(image,in:CGRect(x:0,y:0,width:w,height:h))
        guard let small=ctx.makeImage(),let data=NSBitmapImageRep(cgImage:small).representation(using:.jpeg,properties:[.compressionFactor:0.78]),data.count<700000 else{throw LabError("画面过大")}
        var v:[String:Any]=["jpeg":data.base64EncodedString(),"capturedAt":frame.time.timeIntervalSince1970,"width":w,"height":h,"readOnly":true]
        v["cpuPercent"]=frame.cpu;v["gpuPercent"]=frame.gpu;v["log"]=frame.log
        return v
    }
    private(set) var error = ""
    func dismissError(){error=""}
    private var bytes = 0
    private var count = 0
    private var start = Date()
    private var cursor:Int?
    private(set) var playing=false
    var position:Int? {
        get { cursor }
        set {
            playing=false
            cursor=newValue
            if runner==nil,let cursor {seek(cursor)}
        }
    }
    func togglePlayback() {
        if playing {playing=false;seekID=UUID();return}
        guard runner==nil,frames.count>1 else{return}
        let index=cursor==frames.count-1 ? 0 : (cursor ?? 0)
        guard frames.indices.contains(index),let key=frames[...index].lastIndex(where:{$0.sync}) else{return}
        let id=UUID()
        seekID=id;playing=true;seeking=false;error=""
        let decoder=VideoDecoder()
        advance(key,from:index,id:id,decoder:decoder)
    }
    // At most one decoded image can be pending. Never skip frames on a slow display.
    private func advance(_ index:Int,from start:Int,id:UUID,decoder:VideoDecoder) {
        guard playing,seekID==id,runner==nil,frames.indices.contains(index) else{return}
        let frame=frames[index]
        let begin=ProcessInfo.processInfo.systemUptime
        seekQueue.async { [weak self] in
            let image=frame.video.flatMap{try? decoder.decode($0,size:frame.size)?.image}
            DispatchQueue.main.async { [weak self] in
                guard let self,self.playing,self.seekID==id else{return}
                if frame.video != nil && image==nil {self.playing=false;self.error="回放解码失败";return}
                if index>=start {self.cursor=index;self.picture=image}
                let next=index+1
                guard self.frames.indices.contains(next) else{self.playing=false;return}
                let interval=index<start ? 0 : min(0.5,self.frames[next].time.timeIntervalSince(frame.time))
                let delay=max(0,interval-(ProcessInfo.processInfo.systemUptime-begin))
                DispatchQueue.main.asyncAfter(deadline:.now()+delay){[weak self] in
                    self?.advance(next,from:start,id:id,decoder:decoder)
                }
            }
        }
    }
    private func seek(_ index:Int) {
        guard frames.indices.contains(index) else{return}
        if frames[index].video==nil {seekID=UUID();seeking=false;picture=nil;return}
        guard
            let key=frames[...index].lastIndex(where:{$0.sync}) else{return}
        let group=Array(frames[key...index])
        let id=UUID();seekID=id;seeking=true;error=""
        seekQueue.asyncAfter(deadline:.now()+0.035){[weak self] in
            guard DispatchQueue.main.sync(execute:{self?.seekID==id}) else{return}
            let decoder=VideoDecoder()
            var img:CGImage?
            for f in group {
                guard let data=f.video,let pic=try? decoder.decode(data,size:f.size) else{img=nil;break}
                img=pic.image
            }
            let result=img
            DispatchQueue.main.async{[weak self] in
                guard let self,self.seekID==id else{return}
                if let result {
                    self.picture=result
                    self.seeking=false
                } else { self.seeking=false; self.picture=nil; self.error="此帧无法回看" }
            }
        }
    }
    var image:NSImage? {
        if let picture {return NSImage(cgImage:picture,size:.zero)}
        if let current,current.video==nil {return NSImage(data:current.jpeg)}
        return nil
    }
    var jpeg:Data? {
        guard !seeking else{return nil}
        if let picture {return NSBitmapImageRep(cgImage:picture).representation(using:.jpeg,properties:[.compressionFactor:0.94])}
        if let current,current.video==nil {return current.jpeg}
        return nil
    }
    var current: Frame? {
        if let position, frames.indices.contains(position) { return frames[position] }
        return frames.last
    }
    var visible: Bool { runner != nil || !frames.isEmpty }
    func add(_ frame: Frame) {
        if runner != nil && liveFrameStream == nil { liveFrameStream = UUID() }
        frames.append(frame)
        total += frame.bytes
        count += 1; bytes += frame.bytes
        let elapsed = frame.time.timeIntervalSince(start)
        if elapsed >= 1 {
            measuredFPS=Double(count)/elapsed
            rate = String(format:"%.1f fps · %.2f Mbps",Double(count)/elapsed,Double(bytes)*8/elapsed/1e6)
            start = frame.time; count = 0; bytes = 0
        }
        while let first = frames.first, frame.time.timeIntervalSince(first.time) > 30 ||
                frames.count > 1800 || total > 48 * 1024 * 1024 {
            total -= frames.removeFirst().bytes
        }
        while frames.first?.sync == false {total -= frames.removeFirst().bytes
        }
    }
    func play(_ peer: Peer, edge: Int, fps:Int=30, retry:Bool=true) {
        let channel=peer.channels[Feature.window.id]
        guard peer.link.ready,channel.phase == .active,!channel.session.isEmpty else{return}
        resetStream()
        let id=channel.session, job=Runner(),decoder=VideoDecoder()
        let args=["video-feed",peer.link.token,peer.address(.performance),id,String(edge),String(fps)]
        runner=job
        func fallback(){
            guard self.runner===job,channel.session==id,channel.phase == .active,peer.link.ready else{return}
            if retry && self.frames.isEmpty {
                DispatchQueue.main.asyncAfter(deadline:.now()+0.45) { [weak self,weak peer,weak job] in
                    guard let self,let peer,let job,self.runner===job,channel.session==id,
                          channel.phase == .active,peer.link.ready else{return}
                    self.play(peer,edge:edge,fps:fps,retry:false)
                }
            } else { self.legacyFeed(peer,edge:min(edge,1280)) }
        }
        do {
            try job.start(args,video:{ [weak self,weak peer,weak job] lines in
                // This closure runs on the serial pipe reader, off the UI thread.
                var batch=[(VideoStats,VideoDecoder.Picture,Double)]()
                do {
                    for line in lines {
                        let parts=line.split(separator:" ",maxSplits:1)
                        guard parts.count==2,let packet=Data(base64Encoded:String(parts[1])) else{throw LabError("无效视频数据")}
                        let stats=try JSONDecoder().decode(VideoStats.self,from:Data(parts[0].utf8))
                        let begin=ProcessInfo.processInfo.systemUptime
                        if let decoded=try decoder.decode(packet,size:CGSize(width:stats.width,height:stats.height)) {
                            batch.append((stats,decoded,(ProcessInfo.processInfo.systemUptime-begin)*1000))
                        }
                    }
                } catch {return { [weak job] in job?.stop(graceful:false) }}
                let hardware=decoder.hardware
                return { [weak self,weak peer,weak job] in
                    guard let self,let peer,let job,self.runner===job,channel.phase == .active,channel.session==id else{return}
                    let metrics=peer.channels[Feature.performance.id]
                    let logs=peer.channels[Feature.logs.id]
                    let sample=metrics.phase == .active ? metrics.samples.last?.current : nil
                    for (m,pic,ms) in batch {
                        self.picture=pic.image
                        self.add(.init(time:Date(),jpeg:Data(),cpu:sample?.cpuPercent,gpu:sample?.gpus.compactMap(\.usagePercent).max(),
                            log:logs.phase == .active ? logs.logs.last.map{String($0.prefix(180))} : nil,
                            video:pic.packet,sync:pic.sync,size:CGSize(width:m.width,height:m.height)))
                        self.codec="H.264 · "+(m.hw ? "硬编" : "软编")+" / "+(hardware ? "硬解" : "软解")
                        self.timing=String(format:"%@ %.1f ms · 编码调用 %.1f ms · 接收 %.1f ms · 解码 %.1f ms",m.direct==true ? "GPU 直传" : m.gpu_conversion==true ? "GPU 转换" : m.wgc ? "WGC" : "采集",Double(m.capture_us)/1000,Double(m.encode_us)/1000,Double(m.receive_us)/1000,ms)
                    }
                }
            },line:{_,_ in},end:{_ in fallback()})
        } catch {fallback()}
    }
    private(set) var timing=""
    private func legacyFeed(_ peer: Peer, edge: Int) {
        let channel = peer.channels[Feature.window.id]
        guard peer.link.ready, channel.phase == .active, !channel.session.isEmpty else { return }
        resetStream()
        let id = channel.session, job = Runner()
        runner = job
        codec="JPEG"
        do {
            try job.start(["preview-feed",id,String(edge)],line:{ [weak self,weak peer,weak job] status,lines in
                guard let self, let job, let peer, self.runner === job,
                      channel.session == id, channel.phase == .active, let line=lines.last else { return }
                if status {
                    if let reason = lines.first(where: { $0.hasPrefix("Error: ") }) {
                        self.error = String(reason.dropFirst(7).prefix(160))
                    }
                    return
                }
                guard let jpeg=Data(base64Encoded:line), jpeg.count < 6*1024*1024 else { return }
                let metrics=peer.channels[Feature.performance.id]
                let logs=peer.channels[Feature.logs.id]
                let sample=metrics.phase == .active ? metrics.samples.last?.current : nil
                self.picture=nil
                self.add(.init(time:Date(),jpeg:jpeg,cpu:sample?.cpuPercent,
                    gpu:sample?.gpus.compactMap(\.usagePercent).max(),
                    log:logs.phase == .active ? logs.logs.last.map{String($0.prefix(180))} : nil))
            },end:{[weak self,weak job] _ in
                guard let self,let job,self.runner === job else { return }
                self.previewEnded(desktop:channel.desktop)
            })
        } catch { runner=nil; self.error=error.localizedDescription }
    }
    func previewEnded(desktop: Bool) {
        // Seeking the last H.264 frame clears playback errors. Preserve the
        // actual streaming failure across that seek.
        let reason = error
        pause()
        if !reason.isEmpty && !reason.contains("预览不可用") {
            error = reason
        } else {
            error = desktop ? "预览中断，请确认 Windows 已解锁再返回实时"
                            : "预览中断，请解锁 Windows 并将应用置于前台，再返回实时"
        }
    }
    func pause() {
        let old=runner
        runner=nil; liveFrameStream=nil
        old?.stop(graceful:false)
        position=frames.indices.last
    }
    private func resetStream() {
        liveFrameStream=nil
        let old=runner;runner=nil;old?.stop(graceful:false)
        position=nil;error="";seekID=UUID();seeking=false;timing=""
        start=Date();rate="";measuredFPS=nil;count=0;bytes=0
    }
    func stop() {
        resetStream()
        frames.removeAll(); total=0; picture=nil;codec=""
    }
}

private struct WindowPicker: View {
    let peer: Peer
    let channel: Channel
    let select: (String,String) -> Void
    @State private var menu: RemoteWindows?
    @State private var fetching=false
    @State private var filter=""
    @State private var issue=""
    @State private var showing=false
    private func refresh(_ item: RemoteWindow?=nil) {
        guard peer.link.ready, !fetching else { return }
        let token=peer.link.token, addr=peer.address(.performance)
        fetching=true; issue=""
        DispatchQueue.global(qos:.userInitiated).async {
            let result=Result { () -> Data in
                if let item {
                    let q:[String:Any]=["name":item.exe,"pid":item.pid,"candidate":item.id]
                    return try Runner.query(["select-window",token,addr],input:JSONSerialization.data(withJSONObject:q))
                }
                return try Runner.query(["available-windows",token,addr])
            }
            DispatchQueue.main.async {
                fetching=false
                guard peer.link.ready,peer.link.token==token else {return}
                do {
                    let data=try result.get()
                    if let item {
                        struct Picked:Decodable {let appId:String}
                        let id=try JSONDecoder().decode(Picked.self,from:data).appId
                        guard id.count==24,id.allSatisfy({$0.isHexDigit}) else {throw LabError("窗口已变更")}
                        showing=false
                        select("app:"+id,item.label)
                    } else {menu=try JSONDecoder().decode(RemoteWindows.self,from:data)}
                } catch { issue=error.localizedDescription; menu=nil }
            }
        }
    }
    private var title: String {
        if channel.desktop {return "整个桌面"}
        if let target=channel.selectedWindow, target.id==channel.runID {return target.title}
        return channel.runID == nil ? "选择画面" : "应用窗口"
    }
    var body: some View {
        Button {
            filter=""; menu=nil; showing=true; refresh()
        } label: {
            HStack(spacing:7) {
                Image(systemName:channel.desktop ? "display" : "macwindow")
                Text(verbatim:title).fontWeight(.medium).lineLimit(1).truncationMode(.middle)
                Image(systemName:"chevron.down").font(.caption2).foregroundStyle(.secondary)
            }
        }.buttonStyle(.plain).disabled(channel.pending || channel.locked)
        .popover(isPresented:$showing,arrowEdge:.bottom) {
            VStack(alignment:.leading,spacing:10) {
                Button("整个桌面",systemImage:"display") {
                    showing=false;select("desktop-control","整个桌面")
                }
                Divider()
                HStack {
                    TextField("搜索窗口或进程",text:$filter).textFieldStyle(.roundedBorder)
                    if fetching {ProgressView().controlSize(.small)}
                    Button {refresh()} label:{Image(systemName:"arrow.clockwise")}.disabled(fetching)
                }
                if !issue.isEmpty {Text(issue).font(.caption).foregroundStyle(.orange)}
                ScrollView {
                    LazyVStack(alignment:.leading,spacing:4) {
                        ForEach((menu?.windows ?? []).filter { filter.isEmpty || $0.label.localizedCaseInsensitiveContains(filter) || $0.exe.localizedCaseInsensitiveContains(filter) }) { item in
                            Button { refresh(item) } label: {
                                HStack {
                                    Image(systemName:"macwindow").foregroundStyle(item.foreground ? Color.accentColor : .secondary)
                                    Text(verbatim:item.label).lineLimit(1).truncationMode(.middle)
                                    Spacer()
                                    Text("#"+String(item.pid)).font(.caption).foregroundStyle(.secondary)
                                }.padding(.vertical,5).contentShape(Rectangle())
                            }.buttonStyle(.plain).help(item.exe).disabled(fetching)
                        }
                    }
                }.frame(height:220)
            }.padding(14).frame(width:350)
        }
    }
}

struct WindowView: View {
    let peer: Peer
    private var live:LiveFeed {peer.live}
    @State private var edge=1280
    @State private var fps=30
    @State private var autoPreview: String?
    private func select(_ target:String,_ label:String) {
        guard channel.accepts(target) else{return}
        channel.selectedWindow=(target,label)
        channel.shot=nil
        if channel.phase == .active && channel.runID==target {
            live.play(peer,edge:edge,fps:fps);return
        }
        autoPreview=target
        channel.follow(peer,run:target)
    }
    @ViewBuilder private var preview: some View {
        if let frame=live.current,let image=live.image {
            let target = PreviewTarget(channel)
            Image(nsImage:image).resizable().scaledToFit()
                .overlay {
                    // Keep the hit area inside the fitted image, excluding the letterbox.
                    if let target {
                        if channel.desktopControl {
                            DesktopInput(channel:channel,target:target,time:frame.time)
                        } else {
                            PreviewInput(channel: channel, target: target, image: image, time: frame.time)
                        }
                    }
                }
                .frame(maxWidth:.infinity).frame(height:canvasHeight)
                .background(.black,in:RoundedRectangle(cornerRadius:8))
                .overlay { if channel.pending { previewProgress } }
            if stats {
                HStack {
                    Text(live.codec).help(live.timing)
                    Text(frame.time,style:.time)
                    if live.runner != nil { Text(live.rate).lineLimit(1) }
                    Spacer()
                    Text("CPU "+percent(frame.cpu))
                    Text("GPU "+percent(frame.gpu))
                    Text(String(format:"缓存 %.1f 秒",live.duration))
                }.monospacedDigit().font(.caption).foregroundStyle(.secondary)
                if let line=frame.log {Text(verbatim:line).lineLimit(1).font(.caption.monospaced()).textSelection(.enabled)}
            }
            if live.runner==nil && live.frames.count>1 {
                HStack {
                    Button(live.playing ? "暂停" : "播放"){live.togglePlayback()}
                    Button("上一帧"){live.position=max(0,(live.position ?? 0)-1)}.disabled(live.position==0)
                    Slider(value:Binding(get:{ Double(live.position ?? live.frames.count-1) },
                    set:{live.position=Int($0)}),in:0...Double(live.frames.count-1),step:1)
                    Button("下一帧"){live.position=min(live.frames.count-1,(live.position ?? 0)+1)}.disabled(live.position==live.frames.count-1)
                    Text(String(format:"−%.3f 秒",live.frames.last!.time.timeIntervalSince(frame.time))).monospacedDigit()
                }
            }
        } else { waitingCanvas }
    }
    private var previewProgress: some View {
        ProgressView().controlSize(.regular).padding(12)
            .background(.regularMaterial, in: Circle())
            .allowsHitTesting(false).accessibilityLabel("正在加载画面")
    }
    private var waitingCanvas: some View {
        RoundedRectangle(cornerRadius:8).fill(.black)
            .frame(maxWidth:.infinity).frame(height:canvasHeight)
            .overlay { previewProgress }
    }
    let channel: Channel
    let legacy: Bool
    @State private var mode = "click"
    @State private var draft = ""
    private let keys = ["enter","escape","tab","backspace","delete","space","left","right","up","down","home","end","page_up","page_down","f5","f8","f10","f11"]
    private func sendText(_ shot: Shot) {
        guard !draft.isEmpty, !channel.pending else { return }
        channel.input(shot.meta.frame, action:["kind":"text","text":draft])
        draft = ""
    }
    private func gesture(_ event: DragGesture.Value, _ shot: Shot, _ size: CGSize) {
        guard channel.click, !channel.pending,
              let a = shot.pixel(event.startLocation, in:size),
              let b = shot.pixel(event.location, in:size) else { return }
        let moved = hypot(event.translation.width,event.translation.height) >= 4
        if legacy {
            if !moved { channel.request(shot.meta.frame, at:a) }
            return
        }
        guard moved == (mode == "drag" || mode == "slider") else { return }
        var action:[String:Any] = ["kind":mode,"x":Int(a.x),"y":Int(a.y)]
        if mode == "drag" {
            action["to_x"] = Int(b.x); action["to_y"] = Int(b.y)
        } else if mode == "slider" {
            action["to_x"] = Int(b.x)
        } else if mode.hasPrefix("wheel") {
            action["kind"] = "scroll"; action["ticks"] = mode == "wheel_up" ? 1 : -1
        }
        channel.input(shot.meta.frame,action:action)
    }
    private func controls(_ shot: Shot) -> some View {
        VStack(spacing: 10) {
            Picker("鼠标",selection:$mode) {
                Text("单击").tag("click")
                Text("双击").tag("double_click")
                Text("右键").tag("right_click")
                Text("拖动").tag("drag")
                Text("滑块").tag("slider")
                Text("上滚").tag("wheel_up")
                Text("下滚").tag("wheel_down")
            }.pickerStyle(.segmented).labelsHidden()
            HStack {
                TextField("向焦点控件发送文本",text:$draft).onSubmit { sendText(shot) }
                Button("发送") { sendText(shot) }.disabled(draft.isEmpty)
                Menu("按键") {
                    ForEach(keys,id:\.self) { key in
                        Button(key.uppercased().replacingOccurrences(of:"_",with:" ")) {
                            channel.input(shot.meta.frame,action:["kind":"key","key":key])
                        }
                    }
                }.fixedSize()
            }
        }.disabled(channel.pending)
    }
    var available = CGSize.zero
    var cinema:Binding<Bool> = .constant(false)
    @State private var stats = false
    private var canvasHeight:CGFloat {
        if available == .zero {return 355}
        let replay:CGFloat = live.runner == nil && live.frames.count>1 ? 42 : 0
        let tools:CGFloat = channel.shot != nil && channel.click ? 92 : 0
        return max(150,available.height-44-replay-tools-(stats ? 48:0))
    }
    private func togglePlayback() {
        channel.shot=nil
        if live.runner == nil {live.play(peer,edge:edge,fps:fps)} else {live.pause()}
    }
    private var options: some View {
        Menu {
            if !legacy {
                Picker("画质",selection:$edge) {
                    Text("省流").tag(640)
                    Text("标准").tag(960)
                    Text("高清").tag(1280)
                    Text("全高清").tag(1920)
                }
                Picker("帧率",selection:$fps) {
                    Text("30 fps").tag(30)
                    Text("60 fps").tag(60)
                }
                Toggle("显示性能",isOn:$stats)
                Toggle("自动录屏",isOn:Binding(get:{peer.autoRecord},set:{peer.setRecording($0)}))
                if channel.canLock || channel.locked {
                    Button(channel.locked ? "解锁应用":"锁定应用") {
                        do {try channel.lock(!channel.locked)} catch {channel.error=error.localizedDescription}
                    }
                }
                Divider()
                Button("保存此帧") {if let data=live.jpeg {save(data,name:"preview.jpg",type:.jpeg,channel:channel)}}
                    .disabled(live.seeking || !live.visible)
                Button("原图") {channel.capture(native:true)}.disabled(channel.phase != .active)
            }
            Button(channel.click ? "截图操作":"截图") {channel.capture()}.disabled(channel.phase != .active)
            if live.visible {Button("清空回放"){live.stop()}}
            if !legacy && channel.busy {Divider();Button("断开画面"){channel.stop()}}
        } label: { Image(systemName:"ellipsis.circle") }
        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize().help("更多").disabled(channel.pending)
    }
    private var toolbar:some View {
        HStack(spacing:14) {
            if !legacy && peer.link.ready {
                WindowPicker(peer:peer,channel:channel,select:select)
            } else {Text("窗口预览")}
            if channel.locked {
                Button{try? channel.lock(false)} label:{Image(systemName:"lock.fill")}.help("解锁应用")
            }
            Spacer(minLength:6)
            if let shot=channel.shot {
                Button("另存为") { save(shot.data,name:"window.png",type:.png,channel:channel) }
                if live.visible {Button("返回实时"){channel.shot=nil;if live.runner==nil {live.play(peer,edge:edge,fps:fps)}}}
            } else if !legacy && channel.phase == .active {
                if channel.runID=="desktop" {
                    Button("只读 · 启用控制"){select("desktop-control","整个桌面")}
                        .help("在 Windows 勾选「允许桌面控制」后点这里")
                }
                if live.runner == nil {
                    if live.visible { Text("回放 · 只读").foregroundStyle(.secondary) }
                    Button("返回实时") {togglePlayback()}.disabled(channel.pending)
                } else {
                    Button {togglePlayback()} label:{ Image(systemName:"pause.fill") }
                        .help("暂停回看").disabled(channel.pending)
                }
            }
            if !legacy && peer.link.ready {
                Button {cinema.wrappedValue.toggle()} label:{
                    Image(systemName:cinema.wrappedValue ? "arrow.down.right.and.arrow.up.left":"arrow.up.left.and.arrow.down.right")
                }.help(cinema.wrappedValue ? "返回设备控制台":"放大画面").keyboardShortcut(.escape,modifiers:[])
            }
            options
        }.buttonStyle(.borderless).frame(height:32).padding(.horizontal,6)
    }
    private func openPreview() {
        guard !legacy,peer.link.ready else {return}
        if !channel.busy && !channel.locked && !live.visible {
            select("desktop-control","整个桌面")
        } else if channel.phase == .active && !live.visible && channel.shot==nil {
            live.play(peer,edge:edge,fps:fps)
        }
    }
    var body: some View {
        VStack(alignment:.leading,spacing:8) {
            toolbar
            if live.visible && channel.shot == nil {
                preview
            } else if let shot = channel.shot, let image = NSImage(data: shot.data) {
                if let hint = shot.meta.hint {
                    Text(hint).font(.caption).foregroundStyle(.secondary)
                }
                if channel.click {
                    if legacy { Text("点选截图直接单击 · 截图 30 秒有效").foregroundStyle(.secondary) }
                    else { controls(shot) }
                }
                GeometryReader { proxy in
                    Image(nsImage: image).resizable().scaledToFit()
                        .frame(width: proxy.size.width, height: proxy.size.height)
                        .contentShape(Rectangle())
                        .allowsHitTesting(channel.click && !channel.pending)
                        .gesture(DragGesture(minimumDistance:0, coordinateSpace:.local).onEnded { event in
                            gesture(event,shot,proxy.size)
                        })
                        .overlay { if channel.pending { previewProgress } }
                }.frame(height:canvasHeight)
            } else if channel.phase == .active && !legacy {
                Button("启动实时预览") {togglePlayback()}
                    .disabled(channel.pending).frame(maxWidth:.infinity).frame(height:canvasHeight)
            } else if channel.busy {
                waitingCanvas
            } else if peer.link.ready {
                Button("打开桌面",systemImage:"display"){select("desktop-control","整个桌面")}
                    .frame(maxWidth:.infinity).frame(height:canvasHeight)
            } else {
                ContentUnavailableView("暂无截图", systemImage:"photo").frame(height:175)
            }
        }
        .overlay(alignment:.bottom) {
            let message = channel.error.isEmpty ? live.error : channel.error
            if !message.isEmpty && !legacy {
                HStack {
                    Text(message).lineLimit(2)
                    Button {channel.error=""; live.dismissError()} label:{Image(systemName:"xmark")}
                }.font(.callout).padding(9).background(.regularMaterial,in:RoundedRectangle(cornerRadius:9)).padding(8)
            }
        }
        .onAppear {openPreview()}
        .onChange(of:fps) {_,_ in if live.runner != nil {live.play(peer,edge:edge,fps:fps)} }
        .onChange(of:edge) {_,_ in if live.runner != nil {live.play(peer,edge:edge,fps:fps)} }
        .onChange(of:channel.session) {_,id in
            guard !id.isEmpty else {return}
            let selected=autoPreview==channel.runID
            autoPreview=nil
            if (channel.desktop || selected) && live.runner==nil {live.play(peer,edge:edge,fps:fps)}
        }
        .onDisappear {autoPreview=nil}
    }
}

struct PackageView: View {
    let channel: Channel
    var body: some View {
        VStack(alignment: .leading,spacing: 14) {
            HStack(spacing: 14) {
                Image(systemName: "doc.zipper").font(.largeTitle).foregroundStyle(.blue)
                VStack(alignment: .leading,spacing: 5) {
                    Text(channel.file?.lastPathComponent ?? "选择 ZIP 文件").font(.headline).lineLimit(1).truncationMode(.middle)
                    if let url = channel.file, let size = try? url.resourceValues(forKeys:[.fileSizeKey]).fileSize {
                        Text(bytes(Int64(size))).foregroundStyle(.secondary)
                    } else { Text("最大 8 GiB").foregroundStyle(.secondary) }
                }
                Spacer()
                Button("选择文件…") {
                    let panel = NSOpenPanel()
                    panel.allowedContentTypes = [.zip]
                    if panel.runModal() == .OK {
                        channel.file = panel.url
                        channel.digest = ""; channel.progress = 0; channel.note = ""; channel.error = ""
                    }
                }.disabled(channel.busy)
            }
            if !channel.digest.isEmpty {
                Text("SHA-256  " + channel.digest).font(.system(.caption,design: .monospaced)).textSelection(.enabled)
                HStack {
                    ProgressView(value: Double(channel.progress), total:100)
                    Text("\(channel.progress)%").monospacedDigit()
                }
            }
        }.panel()
    }
}

struct LogView: View {
    let channel: Channel
    @State private var filter = ""
    @State private var follow = true
    var body: some View {
        let shown = channel.logs.filter { filter.isEmpty || $0.localizedCaseInsensitiveContains(filter) }
        VStack(spacing: 12) {
            HStack {
                TextField("搜索最近 500 行",text:$filter).textFieldStyle(.roundedBorder)
                Toggle("跟随",isOn:$follow)
                Button("清空") { channel.logs = [] }
                Button("导出 \(shown.count) 行") {
                    save(Data((shown.joined(separator:"\n")+"\n").utf8), name:"DeviceLab.log",type:.plainText,channel:channel)
                }.disabled(shown.isEmpty)
            }
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading,spacing: 3) {
                        Text(verbatim: shown.isEmpty ? "暂无匹配日志" : shown.joined(separator:"\n"))
                            .textSelection(.enabled).font(.system(.callout,design: .monospaced)).lineSpacing(4)
                            .frame(maxWidth:.infinity,alignment:.leading)
                        Color.clear.frame(height:1).id("end")
                    }.padding(12)
                }.frame(height: 245).background(.primary.opacity(0.045),in: RoundedRectangle(cornerRadius: 9))
                    .onChange(of: shown.last) { if follow { proxy.scrollTo("end") } }
            }
        }.panel()
    }
}

struct WorkspaceStatus: View {
    let link: Workspace
    var body: some View {
        VStack(alignment: .leading,spacing: 14) {
            if !link.error.isEmpty {
                Label(link.error,systemImage: "exclamationmark.triangle.fill").foregroundStyle(.red).textSelection(.enabled)
            } else {
                HStack {
                    if link.code.isEmpty { ProgressView().controlSize(.small) }
                    Text(link.note).font(.headline)
                }
                if !link.code.isEmpty {
                    Text(link.code).font(.system(size: 20,weight: .semibold,design: .monospaced))
                        .lineLimit(1).minimumScaleFactor(0.72).textSelection(.enabled)
                    HStack {
                        Text("请在 5 分钟内核对两端校验码").foregroundStyle(.secondary)
                        Spacer()
                        Button("一致，信任此设备") { link.approve() }.buttonStyle(.borderedProminent)
                    }
                }
            }
        }.panel()
    }
}
