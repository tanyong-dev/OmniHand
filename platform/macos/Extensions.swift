import SwiftUI

struct ExtensionPanel: View {
    struct Entry: Decodable, Identifiable {
        let id, state, capability: String
        let version: String?
        let installed, enabled: Bool
        let tools: [String]
        var status: String {
            switch state {
            case "available": return "可安装"
            case "disabled": return "已停用"
            case "ready": return "已启用"
            case "blocked": return "校验未通过"
            default: return "缺少本地包"
            }
        }
    }
    struct Inventory: Decodable { let extensions: [Entry] }
    let peer: Peer
    @Environment(\.dismiss) private var dismiss
    @State private var entries = [Entry]()
    @State private var issue = ""
    @State private var output = ""
    @State private var busy = false
    @State private var removal: Entry?

    private func request(_ op: String, _ entry: Entry? = nil, tool: String? = nil) {
        guard !busy, peer.link.ready else { return }
        let token = peer.link.token
        let args = ["extension-request", token, peer.address(.performance)]
        var request = ["op": op]
        request["id"] = entry?.id
        request["tool"] = tool
        let payload = request
        issue = ""
        output = ""
        busy = true
        Task {
            defer { busy = false }
            do {
                let data = try await Task.detached {
                    try Runner.query(args, input: JSONEncoder().encode(payload))
                }.value
                guard peer.link.ready, token == peer.link.token else { return }
                let decoder = JSONDecoder()
                switch op {
                case "list":
                    entries = try decoder.decode(Inventory.self, from: data).extensions
                case "call":
                    guard let response = try JSONSerialization.jsonObject(with: data) as? [String:Any],
                          let result = response["result"] as? [String:Any] else { throw LabError("扩展未返回结果") }
                    let text = try JSONSerialization.data(withJSONObject:result,options:[.prettyPrinted,.sortedKeys])
                    output = String(decoding:text,as:UTF8.self)
                default:
                    let updated = try decoder.decode(Entry.self, from: data)
                    if let index = entries.firstIndex(where: { $0.id == updated.id }) { entries[index] = updated }
                }
            } catch {
                issue = String(error.localizedDescription.split(separator:"\n").last ?? "扩展不可用")
                if issue == "未知操作" { issue = "请将 Windows 设备端更新到 0.15 或更高版本" }
            }
        }
    }

    var body: some View {
        VStack(alignment:.leading, spacing:16) {
            HStack {
                Label("设备扩展", systemImage:"puzzlepiece.extension").font(.title2.bold())
                Text(peer.device.name).foregroundStyle(.secondary).lineLimit(1)
                Spacer()
                if busy { ProgressView().controlSize(.small) }
                Button { request("list") } label: { Image(systemName:"arrow.clockwise") }
                    .help("刷新扩展").disabled(busy)
            }
            ForEach(entries) { entry in
                HStack(spacing:14) {
                    VStack(alignment:.leading,spacing:5) {
                        Text(entry.id).font(.headline)
                        Text([entry.version,entry.capability].compactMap{$0}.joined(separator:" · "))
                            .font(.caption.monospaced()).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Text(entry.status).foregroundStyle(entry.enabled ? Color.green : .secondary)
                    if entry.state == "available" {
                        Button("安装") { request("install",entry) }
                    } else if entry.installed {
                        if entry.state != "blocked" {
                            Button(entry.enabled ? "停用" : "启用") {
                                request(entry.enabled ? "disable" : "enable",entry)
                            }
                        }
                        Menu {
                            ForEach(entry.tools,id:\.self) { tool in
                                Button(tool) { request("call",entry,tool:tool) }
                            }
                            Button("卸载",role:.destructive) { removal = entry }
                        } label: { Image(systemName:"ellipsis") }.frame(width:44)
                    }
                }.padding(16).background(.quaternary,in:RoundedRectangle(cornerRadius:10))
                    .disabled(busy)
            }
            if !issue.isEmpty { Text(issue).foregroundStyle(.orange).textSelection(.enabled) }
            if !output.isEmpty {
                ScrollView { Text(verbatim:output).font(.caption.monospaced()).textSelection(.enabled)
                    .frame(maxWidth:.infinity,alignment:.leading) }.frame(height:130)
            }
            HStack { Spacer(); Button("完成") { dismiss() }.keyboardShortcut(.cancelAction) }
        }.padding(22).frame(width:540)
            .onAppear { request("list") }
            .onChange(of:peer.link.ready) { _,ready in if !ready { dismiss() } }
            .onChange(of:peer.link.token) { _,_ in dismiss() }
            .alert("卸载「\(removal?.id ?? "")」？", isPresented:Binding(get:{removal != nil},set:{if !$0 {removal=nil}}),presenting:removal) { item in
                Button("取消",role:.cancel) {}
                Button("卸载",role:.destructive) { request("remove",item) }
            }
    }
}
