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
    @State private var showLogin = false
    @State private var assist = Assist()
    @State private var removal: Peer?
    @State private var terminal: Peer?
    @State private var extensions: Peer?
    @State private var query = ""
    @State private var cinema = false
    @State private var copied = false
    var body: some View {
        let peer = inventory.selected
        let expanded = cinema && peer.tab == .window && peer.link.ready
        HStack(spacing: 0) {
            if !expanded {
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 10) {
                    Image(systemName: "waveform.path.ecg.rectangle.fill")
                        .font(.system(size: 28)).foregroundStyle(.blue)
                    Text("OmniHand").font(.system(size: 19, weight: .bold))
                }.padding(.leading, 7).padding(.vertical, 10)
                Button { assist.pendingID = ""; showLogin = true } label: {
                    Label("通过 ID 连接", systemImage:"rectangle.connected.to.line.below")
                        .frame(maxWidth:.infinity)
                }.buttonStyle(.borderedProminent).controlSize(.large).keyboardShortcut("k")
                row(inventory.local)
                HStack {
                    Text("我的设备").font(.headline).foregroundStyle(.secondary)
                    Spacer()
                    Button { edit = Device() } label: { Image(systemName: "plus.circle").font(.title3) }
                        .buttonStyle(.plain).help("添加设备").accessibilityLabel("添加设备").keyboardShortcut("n")
                }.padding(.horizontal, 8).padding(.top, 14)
                if inventory.peers.count > 4 || !query.isEmpty {
                    TextField("查找名称、ID 或 IP", text: $query).textFieldStyle(.roundedBorder)
                }
                if inventory.peers.isEmpty && inventory.available.isEmpty && assist.recent.isEmpty {
                    Button { edit = Device() } label: {
                        Label("手动添加设备", systemImage: "plus").frame(maxWidth: .infinity).padding(.vertical, 14)
                    }.buttonStyle(.plain).foregroundStyle(.blue)
                        .background(.blue.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
                        .overlay(RoundedRectangle(cornerRadius: 10).stroke(.blue.opacity(0.3), style: StrokeStyle(dash: [4,4])).allowsHitTesting(false))
                }
                ScrollView {
                    VStack(spacing: 6) {
                        ForEach(inventory.peers.filter { query.isEmpty || $0.device.name.localizedCaseInsensitiveContains(query) || $0.device.ip.contains(query) || $0.device.number?.contains(DeviceLogin.compact(query)) == true }) { peer in
                            row(peer)
                        }
                        ForEach(assist.recent.filter { query.isEmpty || $0.contains(DeviceLogin.compact(query)) }, id: \.self) { id in
                            Button { assist.pendingID = id; showLogin = true } label: {
                                HStack(spacing: 11) {
                                    Image(systemName:"display").font(.title2).frame(width:24)
                                    VStack(alignment:.leading,spacing:4) {
                                        Text(DeviceLogin.formatted(id)).font(.headline.monospacedDigit())
                                        Text("远程桌面").font(.caption).foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                }.padding(12).contentShape(Rectangle())
                            }.buttonStyle(.plain)
                        }
                        if !inventory.available.isEmpty {
                            Text("附近设备").font(.headline).foregroundStyle(.secondary)
                                .frame(maxWidth:.infinity,alignment:.leading).padding(.top,12)
                            ForEach(inventory.available) { host in
                                HStack {
                                    Text(host.label).lineLimit(1).font(.callout)
                                    Spacer()
                                    Button("配对") { inventory.enroll(host) }
                                }.help(host.endpoint)
                            }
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
                    Text("v0.21.0").font(.caption.monospacedDigit())
                }.foregroundStyle(.secondary).padding(.horizontal, 8)
            }.padding(16).frame(width: 233).background(.thinMaterial)
            Divider()
            }
            VStack(alignment: .leading, spacing: 14) {
                if !expanded {
                HStack {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(peer.device.name).font(.system(size: 25, weight: .bold)).lineLimit(1)
                        HStack(spacing: 7) {
                            Circle().fill(peer.link.ready || peer.active > 0 ? Color.green : peer.busy ? .orange : .gray).frame(width: 8, height: 8)
                            if peer.live.runner != nil {
                                Label("录制中",systemImage:"record.circle").foregroundStyle(.red).fixedSize()
                            }
                            Text(peer.local ? (peer.active > 0 ? "本机监控中" : "本机") :
                                (peer.link.ready ? peer.link.mode + (peer.link.p2p ? " · P2P 直连" : " · 已连接") : peer.active > 0 ? "\(peer.active) 个会话" : peer.busy ? "连接中" : peer.discoveryStatus))
                                .help(peer.local ? "这台 Mac" : peer.address(.performance))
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
                        if peer.device.sshConfigured && !peer.link.p2p {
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
                            Button("设备设置") { edit = peer.device }
                            Button("移除设备", role: .destructive) { removal = peer }
                        } label: { Image(systemName: "ellipsis") }
                            .menuStyle(.borderlessButton).frame(width: 42).disabled(peer.busy).help("设备设置")
                    }
                }.controlSize(.large)
                if !peer.local {
                    HStack(spacing: 8) {
                        ForEach(peer.channels, id: \.feature) { channel in
                            let selected = channel.feature == peer.tab
                            Button {
                                peer.tab = channel.feature
                                cinema = peer.tab == .window && peer.link.ready && !peer.legacy
                            } label: {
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
                }
                if peer.tab == .window && peer.link.ready && !peer.legacy {
                    GeometryReader { geo in
                        WindowView(peer:peer,channel:peer.channel,legacy:false,available:geo.size,cinema:$cinema)
                    }.id(peer.id)
                } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        if peer.local { SharingCard(assist:assist) }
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
                }
            }.padding(expanded ? 8 : 22).frame(maxWidth: .infinity,maxHeight: .infinity,alignment: .topLeading)
                .background(Color(nsColor: .windowBackgroundColor))
        }.frame(minWidth: 925, minHeight: 610)
        .onChange(of:peer.link.ready) { _, ready in if !ready { cinema=false } }
        .safeAreaInset(edge:.top) {
            if assist.connected && !peer.local {
                HStack {
                    Label(assist.note,systemImage:"display")
                    Spacer()
                    Button("本机设置"){inventory.selectedID=inventory.local.id}
                    Button("断开连接"){assist.disconnect()}
                }.padding(10).background(.regularMaterial)
            }
        }
        .task { await assist.launch(); await assist.reloadRecent() }
        .onDisappear {assist.stop()}
        .sheet(isPresented: $showLogin) { DeviceLoginSheet(assist:assist,inventory:inventory) }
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
                    Text(peer.local ? "macOS" : peer.link.ready ? "已连接" : peer.busy ? "连接中" : peer.discoveryStatus).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
                Spacer()
                Circle().fill(peer.link.ready || peer.active > 0 ? Color.green : peer.busy ? .orange : .gray).frame(width: 8,height: 8)
            }.padding(12).contentShape(Rectangle())
                .background(selected ? Color.blue.opacity(0.13) : .clear, in: RoundedRectangle(cornerRadius: 11))
        }.buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : [])
    }
}

private struct DeviceLoginSheet: View {
    @Bindable var assist:Assist
    @State private var desktop=true
    let inventory: Inventory
    @Environment(\.dismiss) private var dismiss
    @State private var code = ""
    @State private var password = ""
    @State private var pending: Peer?
    @State private var forgetting = false
    @State private var forgetError = false
    @FocusState private var editingCode: Bool
    private var number: String { DeviceLogin.compact(code) }
    private var existing: Peer? { desktop ? nil : inventory.peers.first { $0.device.number == number && $0.paired } }
    private var busy: Bool { pending?.link.busy == true }
    private var saved: Bool { desktop && assist.recent.contains(number) }
    private var canConnect: Bool {
        DeviceLogin.validNumber(number) && (desktop ? assist.canDial && number != DeviceLogin.compact(assist.number) && (saved || !password.isEmpty) : existing != nil || DeviceLogin.validPassword(DeviceLogin.compact(password)))
    }
    private func connect() {
        guard canConnect, !busy else { return }
        if desktop {
            assist.start(number:number,password:password)
            password=""
            assist.viewing=true
            return
        }
        if let existing {
            inventory.selectedID = existing.id
            if !existing.busy { existing.link.connect(existing) }
            dismiss()
            return
        }
        let device = Device(name:"Windows " + DeviceLogin.formatted(number),crossNetwork:true,number:number)
        let peer = Peer(device)
        peer.inventory = inventory
        pending = peer
        peer.link.connect(peer,password:DeviceLogin.compact(password))
        password = ""
    }
    var body: some View {
        VStack(alignment:.leading,spacing:18) {
            Text("通过 ID 连接").font(.title2.bold())
            VStack(alignment:.leading,spacing:6) {
                Picker("连接方式",selection:$desktop){
                    Text("远程桌面").tag(true)
                    Text("配对 Windows 调试").tag(false)
                }.pickerStyle(.segmented).labelsHidden().onChange(of:desktop){_,_ in password="";pending=nil}
                Text("设备 ID").font(.headline)
                TextField("9 位数字",text:$code).focused($editingCode)
                    .onChange(of:code) { _,_ in if !busy { pending=nil; password="" } }
            }.disabled(busy)
            if existing != nil {
                Label("已配对，可直接连接",systemImage:"checkmark.shield").foregroundStyle(.secondary)
            } else if busy {
                HStack { ProgressView().controlSize(.small); Text(pending?.link.note ?? "连接中…") }
            } else {
                VStack(alignment:.leading,spacing:6) {
                    HStack {
                        Text(saved ? "已记住密码" : desktop ? "随机密码或安全密码" : "配对密码").font(.headline)
                        Spacer()
                        if saved { Button("忘记") { forgetting = true }.controlSize(.small).disabled(!assist.canDial) }
                    }
                    SecureField(saved ? "留空重连，或输入新密码" : desktop ? "输入对方的密码" : "16 位字母和数字",text:$password)
                    Text(desktop ? (!assist.canDial ? "请先断开当前远程桌面。" : !number.isEmpty && number == DeviceLogin.compact(assist.number) ? "请输入其他设备的 ID。" : saved ? "留空重连，密码更改后可直接输入新密码。" : "连接成功后记住此设备的密码。") : "调试配对密码验证后将获得完全授权。").font(.callout).foregroundStyle(.secondary)
                    if forgetError {Text("无法移除保存的密码").foregroundStyle(.red)}
                }
                if let error = pending?.link.error, !error.isEmpty {
                    Text(error).foregroundStyle(.red).fixedSize(horizontal:false,vertical:true)
                }
            }
            HStack {
                Spacer()
                Button("取消") { pending?.disconnect(); dismiss() }.keyboardShortcut(.cancelAction)
                Button(saved ? "重新连接" : "连接",action:connect).buttonStyle(.borderedProminent)
                    .keyboardShortcut(.defaultAction).disabled(!canConnect || busy)
            }
        }.padding(24).frame(width:390).textFieldStyle(.roundedBorder).controlSize(.large)
            .onAppear {
                if let first = assist.recent.first {
                    code=DeviceLogin.formatted(assist.pendingID.isEmpty ? first : assist.pendingID)
                }
                editingCode=true
            }
            .alert("忘记设备 \(number) 保存的密码？",isPresented:$forgetting) {
                Button("取消",role:.cancel){}
                Button("忘记",role:.destructive){
                    let target = number
                    password=""
                    Task { forgetError = !(await assist.forget(target)) }
                }
            }
            .sheet(isPresented:$assist.viewing) { DesktopViewer(assist:assist) }
            .interactiveDismissDisabled(busy)
            .onChange(of:pending?.link.ready) { _, ready in if ready == true { dismiss() } }
    }
}

struct Editor: View {
    let inventory: Inventory
    @State var device: Device
    @State private var routeSource: String?
    @Environment(\.dismiss) var dismiss
    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            Text(inventory.peers.contains { $0.id == device.id } ? "编辑设备" : "添加 Windows 设备").font(.title2.bold())
            if let number = device.number {
                LabeledContent("设备 ID") { Text(DeviceLogin.formatted(number)).monospacedDigit().textSelection(.enabled) }
            }
            TextField("设备名称", text: $device.name)
            TextField("局域网 IPv4", text: $device.ip)
                .onChange(of:device.ip, initial:true) { _, ip in
                    routeSource = ManualRoute.crossSubnetSource(for:ip)
                }
            if let routeSource {
                Text("跨网段连接时，在 Windows「局域网」中允许此 Mac 的 IP \(routeSource)。")
                    .font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
                    .fixedSize(horizontal:false,vertical:true)
            }
            LabeledContent("设备端口") { TextField("47321", text: $device.ports[0]).frame(width: 95) }
            Toggle("跨网直连",isOn:Binding(get:{device.crossNetwork == true},set:{device.crossNetwork=$0}))
                .help("配对后通过 signal.tanyarc.com 查询在线状态和交换加密地址，画面与文件仅在设备间直传。")
            if device.crossNetwork == true {
                Text("在 Windows 勾选「跨网直连」。首次使用 ID 和密码时，请从侧栏「通过 ID 连接」进入。P2P 不提供 SSH。")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal:false,vertical:true)
            }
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
