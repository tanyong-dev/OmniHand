import SwiftUI
import Darwin

// Byte cursors are independent for the two pipes. Keep bounded data in memory
// for the current device connection. Don't cut valid UTF-8 across two reads.
struct OutputTail {
    private var data = Data()
    private var base = 0
    var count: Int { base + data.count }
    mutating func append(_ chunk: Data) {
        data.append(chunk)
        let trim = data.count - 262144
        if trim > 0 { data.removeFirst(trim); base += trim }
    }
    func read(_ offset: Int, ended: Bool) throws -> (String,Int,Bool) {
        guard offset >= 0 && offset <= count else { throw LabError("输出偏移超出范围") }
        let start = max(offset,base)
        var end = min(count,start + 32768)
        if end < count || !ended {
            var pos = end
            while pos > start && end-pos < 4 {
                pos -= 1
                let byte = data[data.startIndex + pos-base]
                if byte & 0xc0 == 0x80 { continue }
                let width = byte < 192 ? 1 : byte < 224 ? 2 : byte < 240 ? 3 : 4
                if pos + width > end { end = pos }
                break
            }
        }
        let slice = data.dropFirst(start-base).prefix(end-start)
        return (String(decoding:slice,as:UTF8.self),end,offset<base)
    }
    var text: String { String(decoding:data.suffix(32768),as:UTF8.self) }
}

@Observable final class SSHJob: Identifiable {
    let id = UUID().uuidString
    let kind: String
    private let process = Process()
    private let input = Pipe()
    private let writer = DispatchQueue(label:"DeviceLab.SSH.input")
    private(set) var out = OutputTail()
    private(set) var err = OutputTail()
    private(set) var exit: Int32?
    private(set) var state = "running"
    private var queued = 0
    var active: Bool { exit == nil }
    var summary: [String:Any] {
        var v: [String:Any] = ["jobId":id,"kind":kind,"state":state,"stdoutBytes":out.count,"stderrBytes":err.count]
        if let exit { v["exitCode"] = exit }
        return v
    }
    func report(_ a:Int, _ b:Int) throws -> [String:Any] {
        let (stdout,i,x) = try out.read(a,ended:!active)
        let (stderr,j,y) = try err.read(b,ended:!active)
        var v = summary
        v["stdout"] = stdout; v["stderr"] = stderr
        v["nextStdout"] = i; v["nextStderr"] = j
        v["truncated"] = x || y
        v["more"] = (i < out.count && i > a) || (j < err.count && j > b)
        return v
    }
    init(device:Device, request:[String:Any], timeout:Int?) throws {
        guard let kind = request["kind"] as? String, ["exec","terminal","transfer"].contains(kind),
              let alias = device.sshProfile, !alias.isEmpty else { throw LabError("请先设置 SSH 别名") }
        self.kind = kind
        if let timeout, !(1...Int(Int32.max)).contains(timeout) { throw LabError("超时秒数无效") }
        var packet = try JSONSerialization.data(withJSONObject:request,options:[.withoutEscapingSlashes])
        guard packet.count < 65536 else { throw LabError("请求太长，请改传文件") }
        packet.append(10)
        let output = Pipe(), errors = Pipe()
        process.executableURL = Runner.executable
        process.arguments = ["ssh-worker",device.ip,alias] + (device.sshAnchor.map { [$0] } ?? [])
        process.standardInput = input
        process.standardOutput = output
        process.standardError = errors
        let handle = input.fileHandleForWriting
        _ = fcntl(handle.fileDescriptor,F_SETNOSIGPIPE,1)
        try process.run()
        let group = DispatchGroup()
        for (isError,pipe) in [(false,output),(true,errors)] {
            DispatchQueue.global(qos:.userInitiated).async(group:group) { [weak self] in
                let slots = DispatchSemaphore(value:4)
                while true {
                    let data = pipe.fileHandleForReading.availableData
                    if data.isEmpty { return }
                    slots.wait()
                    DispatchQueue.main.async {
                        defer { slots.signal() }
                        if isError { self?.err.append(data) }
                        else { self?.out.append(data) }
                    }
                }
            }
        }
        DispatchQueue.global().async(group:group) { [process] in process.waitUntilExit() }
        group.notify(queue:.main) { [self] in
            exit = process.terminationStatus
            if state == "running" { state = exit == 0 ? "exited" : "failed" }
            writer.async { try? handle.close() }
        }
        let launch = packet
        writer.async {
            try? handle.write(contentsOf:launch)
            if kind != "terminal" { try? handle.close() }
        }
        if let timeout {
            DispatchQueue.main.asyncAfter(deadline:.now()+Double(timeout)) { [weak self] in self?.stop("timedOut") }
        }
    }
    func send(_ text:String) throws {
        guard state == "running", kind == "terminal", process.isRunning else { throw LabError("终端已结束") }
        let bytes = Data(text.utf8)
        guard !bytes.isEmpty, queued + bytes.count <= 65536 else { throw LabError("终端输入为空或繁忙") }
        queued += bytes.count
        writer.async { [weak self,handle=input.fileHandleForWriting] in
            let ok = (try? handle.write(contentsOf:bytes)) != nil
            DispatchQueue.main.async {
                self?.queued -= bytes.count
                if !ok { self?.err.append(Data("终端写入失败\n".utf8)) }
            }
        }
    }
    func stop(_ reason:String = "stopped") {
        guard state == "running",process.isRunning else { return }
        state = reason
        process.terminate()
        DispatchQueue.main.asyncAfter(deadline:.now()+1) { [process] in
            if process.isRunning { kill(process.processIdentifier,SIGKILL) }
        }
    }
}

@Observable final class SSHDesk {
    private(set) var jobs = [SSHJob]()
    var active: Int { jobs.filter(\.active).count }
    func close() {
        jobs.forEach { $0.stop() }
        jobs.removeAll()
    }
    func call(_ op:String, device:Device, value:String) throws -> [String:Any] {
        if op == "sshStop" {
            guard let job=jobs.first(where:{$0.id==value}) else { throw LabError("未找到本次连接的任务") }
            job.stop()
            return job.summary
        }
        guard let body=try JSONSerialization.jsonObject(with:Data(value.utf8)) as? [String:Any] else { throw LabError("无效请求") }
        if op == "sshStart", let spec=body["job"] as? [String:Any] {
            guard active < 16 else { throw LabError("已有 16 个活动任务") }
            let job = try SSHJob(device:device,request:spec,timeout:body["timeout"] as? Int)
            if jobs.count >= 32, let done=jobs.firstIndex(where:{!$0.active}) { jobs.remove(at:done) }
            jobs.append(job)
            return job.summary
        }
        guard let id=body["jobId"] as? String, let job=jobs.first(where:{$0.id==id}) else { throw LabError("未找到本次连接的任务") }
        if op == "sshRead" { return try job.report(body["stdout"] as? Int ?? 0,body["stderr"] as? Int ?? 0) }
        guard op == "sshWrite",let text=body["text"] as? String else { throw LabError("无效终端请求") }
        try job.send(text)
        return job.summary
    }
}
extension Peer {
    func sshCall(_ op:String, _ value:String) throws -> [String:Any] {
        guard link.ready,!legacy,!local else { throw LabError("请先连接设备") }
        guard !link.p2p else { throw LabError("P2P 连接不提供 SSH，请通过局域网直连") }
        guard device.sshConfigured else { throw LabError("请在编辑设备中设置 SSH 别名") }
        return try ssh.call(op,device:device,value:value)
    }
}

struct SSHPanel: View {
    let peer: Peer
    @Environment(\.dismiss) private var dismiss
    @State private var selection = ""
    @State private var command = ""
    @State private var shell = "powershell"
    @State private var directory = ""
    @State private var line = ""
    @State private var issue = ""
    @State private var files = false
    @State private var upload = true
    @State private var recursive = false
    @State private var resume = false
    @State private var local = ""
    @State private var remote = ""
    private var job: SSHJob? { peer.ssh.jobs.first { $0.id == selection } ?? peer.ssh.jobs.last }
    private func perform(_ action:() throws -> Void) {
        do { issue = ""; try action() } catch { issue = error.localizedDescription }
    }
    private func launch(_ spec:[String:Any]) {
        perform {
            let data = try JSONSerialization.data(withJSONObject:["job":spec])
            let reply = try peer.sshCall("sshStart",String(decoding:data,as:UTF8.self))
            selection = reply["jobId"] as? String ?? ""
        }
    }
    var body: some View {
        VStack(alignment:.leading,spacing:14) {
            HStack {
                Label(peer.device.sshProfile ?? "SSH",systemImage:"terminal").font(.title2.bold())
                Spacer()
                Text(peer.link.ready ? peer.link.mode : "已断开").foregroundStyle(.secondary)
                Button("完成") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            HStack {
                Picker("",selection:$files) {
                    Text("命令").tag(false)
                    Text("SFTP").tag(true)
                }.pickerStyle(.segmented).labelsHidden().frame(width:180)
                Spacer()
                Button("新建终端",systemImage:"plus.rectangle") { launch(["kind":"terminal"]) }
            }.disabled(!peer.link.ready)
            Group {
                if files {
                    HStack {
                        Picker("",selection:$upload) {
                            Text("上传").tag(true)
                            Text("下载").tag(false)
                        }.labelsHidden().frame(width:100)
                        Toggle("目录",isOn:$recursive)
                        Toggle("续传",isOn:$resume)
                        Spacer()
                        Text("同名目标可能被覆盖").foregroundStyle(.secondary)
                    }
                    TextField("Mac 绝对路径",text:$local)
                    HStack {
                        TextField("远端路径",text:$remote)
                        Button("开始传输") {
                            launch(["kind":"transfer","direction":upload ? "upload":"download","local":local,"remote":remote,"recursive":recursive,"resume":resume])
                        }.disabled(local.isEmpty || remote.isEmpty)
                    }
                } else {
                    HStack {
                        Picker("",selection:$shell) {
                            Text("PowerShell").tag("powershell")
                            Text("CMD").tag("cmd")
                            Text("sh").tag("sh")
                            Text("默认 Shell").tag("default")
                        }.labelsHidden().frame(width:135)
                        TextField("工作目录（可选）",text:$directory).disabled(shell=="default")
                    }
                    HStack {
                        TextField("输入远程命令",text:$command,axis:.vertical).lineLimit(1...4)
                        Button("执行") { launch(["kind":"exec","shell":shell,"cwd":shell=="default" ? "" : directory,"command":command]) }
                            .disabled(command.isEmpty).buttonStyle(.borderedProminent)
                    }
                }
            }.disabled(!peer.link.ready)
            if !issue.isEmpty { Text(issue).foregroundStyle(.red) }
            if let job {
                HStack {
                    Menu {
                        ForEach(peer.ssh.jobs.reversed()) { item in
                            Button("\(item.kind) · \(item.id.prefix(8))") { selection = item.id }
                        }
                    } label: { Text("\(job.kind) · \(job.id.prefix(8))") }.frame(width:185)
                    Spacer()
                    Text(job.exit.map { "退出码 \($0)" } ?? "运行中").foregroundStyle(.secondary)
                    Button("停止") { job.stop() }.disabled(!job.active)
                }
                ScrollViewReader { scroll in
                    ScrollView {
                        VStack(alignment:.leading,spacing:6) {
                            Text(clean(job.out.text)).foregroundStyle(.white)
                            Text(clean(job.err.text)).foregroundStyle(.orange)
                            Color.clear.frame(height:1).id("bottom")
                        }.frame(maxWidth:.infinity,alignment:.leading).padding(14)
                    }.font(.system(.body,design:.monospaced)).textSelection(.enabled)
                    .background(Color(white:0.10),in:RoundedRectangle(cornerRadius:10))
                    .onChange(of: job.out.count + job.err.count) { scroll.scrollTo("bottom") }
                }
                if job.kind == "terminal" && job.active {
                    HStack {
                        TextField("发送到当前终端",text:$line).onSubmit { submit(job) }
                        Button("发送") { submit(job) }
                        Button("Ctrl+C") { perform { try job.send("\u{3}") } }
                    }
                }
            } else {
                ContentUnavailableView("暂无任务",systemImage:"terminal")
            }
        }.textFieldStyle(.roundedBorder).padding(22).frame(width:730,height:560)
    }
    private func submit(_ job:SSHJob) {
        perform { try job.send(line+"\r"); line="" }
    }
    private func clean(_ s:String)->String {
        s.replacingOccurrences(of:"\u{1b}\\[[0-?]*[ -/]*[@-~]",with:"",options:.regularExpression)
    }
}
