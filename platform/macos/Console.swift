import SwiftUI

extension View {
    func panel() -> some View {
        padding(18).frame(maxWidth: .infinity, alignment: .leading)
            .background(Color(nsColor: .controlBackgroundColor), in: RoundedRectangle(cornerRadius: 15))
            .overlay(RoundedRectangle(cornerRadius: 15).stroke(.primary.opacity(0.075)))
    }
}

struct Console: View {
    @Bindable var inventory: Inventory
    @State private var edit: Device?
    @State private var removal: Peer?
    @State private var terminal: Peer?
    @State private var extensions: Peer?
    @State private var query = ""
    @State private var copied = false
    var body: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 10) {
                    Image(systemName: "waveform.path.ecg.rectangle.fill")
                        .font(.system(size: 28)).foregroundStyle(.blue)
                    Text("OmniHand").font(.system(size: 19, weight: .bold))
                }.padding(.leading, 7).padding(.vertical, 10)
                row(inventory.local)
                HStack {
                    Text("测试设备").font(.headline).foregroundStyle(.secondary)
                    Spacer()
                    Button { edit = Device() } label: { Image(systemName: "plus.circle").font(.title3) }
                        .buttonStyle(.plain).help("添加设备").accessibilityLabel("添加设备").keyboardShortcut("n")
                }.padding(.horizontal, 8).padding(.top, 14)
                if inventory.peers.count > 4 || !query.isEmpty {
                    TextField("查找名称或 IP", text: $query).textFieldStyle(.roundedBorder)
                }
                if inventory.peers.isEmpty {
                    Button { edit = Device() } label: {
                        Label("添加 Windows 设备", systemImage: "plus").frame(maxWidth: .infinity).padding(.vertical, 14)
                    }.buttonStyle(.plain).foregroundStyle(.blue)
                        .background(.blue.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
                        .overlay(RoundedRectangle(cornerRadius: 10).stroke(.blue.opacity(0.3), style: StrokeStyle(dash: [4,4])).allowsHitTesting(false))
                }
                ScrollView {
                    VStack(spacing: 6) {
                        ForEach(inventory.peers.filter { query.isEmpty || $0.device.name.localizedCaseInsensitiveContains(query) || $0.device.ip.contains(query) }) { peer in
                            row(peer)
                        }
                    }
                }
                Divider()
                HStack {
                    if inventory.bridgeFailed {
                        Label("MCP 未连接", systemImage:"exclamationmark.triangle").foregroundStyle(.orange)
                    } else {
                        Button(copied ? "已复制" : "复制 MCP 配置", systemImage:copied ? "checkmark" : "doc.on.doc") {
                            guard let config = ConsoleBridge.configuration else { return }
                            NSPasteboard.general.clearContents()
                            copied = NSPasteboard.general.setString(config, forType:.string)
                            DispatchQueue.main.asyncAfter(deadline:.now()+1.5) { copied = false }
                        }.buttonStyle(.plain).help("复制当前应用的 stdio 配置，用于 AI 跨设备调试")
                    }
                    Spacer()
                    Text("v0.16.0").font(.caption.monospacedDigit())
                }.foregroundStyle(.secondary).padding(.horizontal, 8)
            }.padding(16).frame(width: 233).background(.thinMaterial)
            Divider()
            let peer = inventory.selected
            VStack(alignment: .leading, spacing: 18) {
                HStack {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(peer.device.name).font(.system(size: 25, weight: .bold)).lineLimit(1)
                        HStack(spacing: 7) {
                            Circle().fill(peer.link.ready || peer.active > 0 ? Color.green : peer.busy ? .orange : .gray).frame(width: 8, height: 8)
                            if peer.live.runner != nil {
                                Label("录制中",systemImage:"record.circle").foregroundStyle(.red).fixedSize()
                            }
                            Text(peer.local ? (peer.active > 0 ? "本机监控中" : "本机") :
                                "\(peer.device.ip)  ·  " + (peer.link.ready ? peer.link.mode + " · 已连接" : peer.active > 0 ? "\(peer.active) 个会话" : peer.busy ? "连接中" : "未连接"))
                        }.font(.callout).foregroundStyle(.secondary)
                    }
                    Spacer()
                    if peer.local {
                        Button(peer.busy ? "暂停监控" : "继续监控", systemImage: peer.busy ? "pause" : "play") {
                            if peer.busy { peer.channel.stop() } else { peer.channel.start(peer) }
                        }.disabled(peer.channel.phase == .stopping)
                    } else {
                        if !peer.legacy {
                            Button("扩展",systemImage:"puzzlepiece.extension") { extensions=peer }
                                .disabled(!peer.link.ready)
                        }
                        if peer.device.sshConfigured {
                            Button(peer.ssh.active > 0 ? "SSH · \(peer.ssh.active)" : "SSH",systemImage:"terminal") { terminal=peer }
                                .disabled(!peer.link.ready)
                        }
                        if peer.busy {
                            Button(peer.link.ready || peer.active > 0 ? "断开设备" : "取消连接") { peer.disconnect() }
                        } else if !peer.legacy {
                            Button("连接设备") { peer.link.connect(peer) }
                        }
                        Menu {
                            Button("解除本机配对") { inventory.forget(peer) }
                            Button("编辑设备") { edit = peer.device }
                            Button("移除设备", role: .destructive) { removal = peer }
                        } label: { Image(systemName: "ellipsis") }
                            .menuStyle(.borderlessButton).frame(width: 42).disabled(peer.busy).help("设备设置")
                    }
                }.controlSize(.large)
                if !peer.local {
                    HStack(spacing: 8) {
                        ForEach(peer.channels, id: \.feature) { channel in
                            let selected = channel.feature == peer.tab
                            Button { peer.tab = channel.feature } label: {
                                HStack(spacing: 7) {
                                    Label(channel.feature.title, systemImage: channel.feature.icon)
                                    if channel.busy {
                                        Circle().fill(channel.phase == .active ? Color.green : .orange).frame(width: 7, height: 7)
                                    }
                                }.font(.headline).frame(maxWidth: .infinity).padding(.vertical, 9)
                                    .background(selected ? Color(nsColor: .controlBackgroundColor) : .clear, in: RoundedRectangle(cornerRadius: 9))
                                    .foregroundStyle(selected ? Color.blue : .secondary)
                            }.buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : [])
                        }
                    }.padding(4).background(.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 12))
                }
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        if !peer.local {
                            if !peer.legacy && (peer.link.busy && !peer.link.ready || !peer.link.error.isEmpty) {
                                WorkspaceStatus(link: peer.link)
                            }
                            if !peer.link.busy || peer.link.ready { Connection(peer: peer, channel: peer.channel) }
                        }
                        if !peer.channel.error.isEmpty {
                            Label(peer.channel.error, systemImage: "exclamationmark.triangle.fill")
                                .foregroundStyle(.red).textSelection(.enabled)
                        }
                        switch peer.tab {
                        case .performance: Performance(channel:peer.channel,live:peer.live,logs:peer.channels[Feature.logs.id])
                        case .window: WindowView(peer:peer,channel: peer.channel, legacy: peer.legacy)
                        case .package: PackageView(channel: peer.channel)
                        case .logs: LogView(channel: peer.channel)
                        }
                    }.padding(1)
                }.id(peer.id.uuidString + peer.tab.title)
            }.padding(26).frame(maxWidth: .infinity,maxHeight: .infinity,alignment: .topLeading)
                .background(Color(nsColor: .windowBackgroundColor))
        }.frame(minWidth: 925, minHeight: 610)
        .sheet(item: $extensions) { ExtensionPanel(peer:$0) }
        .sheet(item: $terminal) { SSHPanel(peer:$0) }
        .sheet(item: $edit) { item in Editor(inventory: inventory, device: item) }
        .alert("移除「\(removal?.device.name ?? "")」？", isPresented: Binding(get: { removal != nil }, set: { if !$0 { removal = nil } }), presenting: removal) { peer in
            Button("移除", role: .destructive) { inventory.remove(peer) }
            Button("取消", role: .cancel) {}
        } message: { _ in Text("移除本机设备记录及配对密钥。") }
    }

    private func row(_ peer: Peer) -> some View {
        let selected = peer.id == inventory.selected.id
        return Button { inventory.selectedID = peer.id } label: {
            HStack(spacing: 11) {
                Image(systemName: peer.local ? "laptopcomputer" : "desktopcomputer").font(.title2).frame(width: 24)
                VStack(alignment: .leading, spacing: 4) {
                    Text(peer.device.name).font(.headline).lineLimit(1)
                    Text(peer.local ? "macOS" : peer.device.ip).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
                Spacer()
                Circle().fill(peer.link.ready || peer.active > 0 ? Color.green : peer.busy ? .orange : .gray).frame(width: 8,height: 8)
            }.padding(12).contentShape(Rectangle())
                .background(selected ? Color.blue.opacity(0.13) : .clear, in: RoundedRectangle(cornerRadius: 11))
        }.buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : [])
    }
}

struct Editor: View {
    let inventory: Inventory
    @State var device: Device
    @Environment(\.dismiss) var dismiss
    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            Text(inventory.peers.contains { $0.id == device.id } ? "编辑设备" : "添加 Windows 设备").font(.title2.bold())
            TextField("设备名称", text: $device.name)
            TextField("局域网 IPv4", text: $device.ip)
            LabeledContent("设备端口") { TextField("47321", text: $device.ports[0]).frame(width: 95) }
            TextField("SSH 别名（可选）", text:Binding(get:{device.sshProfile ?? ""},set:{device.sshProfile=$0.isEmpty ? nil : $0}))
            if device.sshConfigured { Text("连接后，AI 可用该 SSH 账户执行命令和传输文件。").font(.callout).foregroundStyle(.secondary) }
            DisclosureGroup("旧版命令行端口") {
                ForEach(Array(Feature.allCases.dropFirst())) { item in
                    LabeledContent(item.title) { TextField(item.title, text: $device.ports[item.id]).frame(width: 95) }
                }
            }
            if let reason = inventory.validate(device), !device.ip.isEmpty {
                Text(reason).foregroundStyle(.orange)
            }
            HStack {
                Spacer()
                Button("取消") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("保存") { inventory.save(device); dismiss() }.keyboardShortcut(.defaultAction)
                    .disabled(inventory.validate(device) != nil)
            }
        }.textFieldStyle(.roundedBorder).controlSize(.large).padding(26).frame(width: 390)
    }
}
