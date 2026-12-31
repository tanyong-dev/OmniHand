// Standard DLGTEMPLATE + DLGITEMTEMPLATE resources. Sizes use system dialog
// units, so Windows scales the controls, font and keyboard navigation together.
const BUTTON: u16 = 0x80;
const STATIC: u16 = 0x82;
const EDIT: u16 = 0x81;
const COMBO: u16 = 0x85;
const TAB: u32 = 0x10000;
const LABEL: u32 = 0x80; // SS_NOPREFIX: file names can contain ampersands
const TEXT: u32 = 0x800000 | TAB | 0x80; // border, ES_AUTOHSCROLL
struct Dialog {
    buf: Vec<u8>,
    count: u16,
    settings_offset: bool,
}
impl Dialog {
    fn words(&mut self, words: &[u16]) {
        for w in words {
            self.buf.extend(w.to_le_bytes());
        }
    }
    fn text(&mut self, s: &str) {
        for w in s.encode_utf16().chain([0]) {
            self.buf.extend(w.to_le_bytes());
        }
    }
    fn item(&mut self, class: u16, id: u16, style: u32, area: [u16; 4], label: &str) {
        while !self.buf.len().is_multiple_of(4) {
            self.buf.push(0);
        }
        self.buf.extend((style | 0x50000000).to_le_bytes()); // visible child
        self.buf.extend(0u32.to_le_bytes());
        let [x, y, w, h] = area;
        // The original workspace coordinates are relative to the detail pane.
        let x = if self.settings_offset { x + 112 } else { x };
        self.words(&[x, y, w, h]);
        self.words(&[id, 0xffff, class]);
        self.text(label);
        self.words(&[0]);
        self.count += 1;
    }
}

fn dialog(style: u32, width: u16, height: u16, title: &str) -> Dialog {
    let mut d = Dialog {
        buf: vec![],
        count: 0,
        settings_offset: false,
    };
    // WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_CENTER | DS_SETFONT
    d.buf.extend((0x80c80840u32 | style).to_le_bytes());
    d.buf.extend(0u32.to_le_bytes());
    d.words(&[0, 0, 0, width, height, 0, 0]);
    d.text(title);
    d.words(&[9]);
    d.text("Microsoft YaHei UI");
    d
}

pub fn lan_template() -> Vec<u8> {
    let mut d = dialog(0, 314, 178, "OmniHand · 局域网连接");
    d.item(STATIC, 100, LABEL, [14, 12, 286, 30], "");
    d.item(
        STATIC,
        101,
        LABEL,
        [14, 46, 286, 13],
        "跨网段 · 额外允许的 Mac IPv4 或私网网段（可选）",
    );
    d.item(EDIT, 102, TEXT, [14, 62, 286, 16], "");
    d.item(
        STATIC,
        103,
        LABEL,
        [14, 82, 286, 26],
        "例如 192.168.2.15 或 192.168.2.0/24。留空仅允许本地子网。",
    );
    d.item(STATIC, 104, LABEL, [14, 108, 286, 30], "应用后将替换此程序在当前网卡和端口的规则，换到公用网络后仍生效。连接仍需配对，不开放 SSH。");
    d.item(BUTTON, 1030, TAB, [14, 145, 72, 20], "移除规则");
    d.item(BUTTON, 1, TAB, [152, 145, 74, 20], "应用规则");
    d.item(BUTTON, 2, TAB | 1, [232, 145, 68, 20], "取消");
    d.buf[8..10].copy_from_slice(&d.count.to_le_bytes());
    d.buf
}

pub fn template() -> Vec<u8> {
    let mut d = dialog(0x02020000, 590, 354, "OmniHand");
    const ACTION: u32 = TAB | 11; // BS_OWNERDRAW
    const FIELD: u32 = TAB | 0x80 | 0x800000;
    // Navigation and title stay in the same place on all three pages.
    d.item(STATIC, 200, LABEL, [35, 15, 86, 20], "OmniHand");
    d.item(BUTTON, 203, ACTION, [9, 43, 104, 19], "通过 ID 连接");
    d.item(BUTTON, 201, ACTION, [9, 71, 104, 31], "这台电脑");
    d.item(STATIC, 204, LABEL, [14, 117, 76, 13], "我的设备");
    d.item(BUTTON, 205, ACTION, [91, 113, 22, 18], "＋");
    for i in 0..4 {
        d.item(BUTTON, 240 + i, ACTION, [9, 136 + i * 28, 104, 25], "");
    }
    d.item(BUTTON, 244, ACTION, [9, 249, 104, 20], "全部设备");
    d.item(BUTTON, 202, ACTION, [9, 288, 104, 24], "调试配置");
    d.item(BUTTON, 44, ACTION, [8, 324, 52, 20], "操作记录");
    d.item(BUTTON, 57, ACTION, [61, 324, 54, 20], "检查更新");
    d.item(STATIC, 206, LABEL, [136, 10, 252, 24], "这台电脑");
    d.item(STATIC, 12, LABEL, [146, 34, 310, 11], "已暂停");
    d.item(STATIC, 56, LABEL | 2, [233, 329, 341, 16], "");
    d.item(BUTTON, 207, ACTION, [501, 15, 74, 21], "暂停监控");
    // This computer
    d.item(STATIC, 210, LABEL, [148, 65, 138, 17], "允许远程控制");
    d.item(BUTTON, 219, ACTION, [484, 60, 78, 21], "暂停接入");
    d.item(STATIC, 211, LABEL, [148, 91, 56, 15], "本机设备 ID");
    d.item(EDIT, 212, TAB | 0x800 | 0x80, [210, 88, 107, 19], "—");
    d.item(BUTTON, 213, ACTION, [326, 86, 43, 20], "复制");
    d.item(STATIC, 214, LABEL, [148, 117, 45, 14], "密码");
    d.item(COMBO, 215, TAB | 0x200000 | 3, [210, 113, 97, 94], "");
    d.item(EDIT, 216, FIELD | 0x20, [312, 112, 122, 18], "");
    d.item(BUTTON, 234, ACTION, [438, 111, 38, 20], "显示");
    d.item(BUTTON, 229, ACTION, [481, 111, 38, 20], "复制");
    d.item(BUTTON, 217, ACTION, [524, 111, 38, 20], "刷新");
    d.item(STATIC, 218, LABEL, [148, 137, 414, 14], "凭 ID 和密码接入");
    d.item(STATIC, 208, LABEL, [137, 162, 286, 14], "Windows");
    d.item(STATIC, 209, LABEL | 2, [448, 162, 126, 14], "最近 5 秒");
    d.item(STATIC, 227, LABEL, [148, 288, 316, 20], "");
    d.item(BUTTON, 228, ACTION, [469, 282, 93, 22], "断开连接");
    // Connection sheet, centered within the workspace. Keep all control IDs stable.
    d.item(STATIC, 220, LABEL, [244, 91, 203, 18], "控制其他设备");
    d.item(STATIC, 221, LABEL, [244, 121, 197, 14], "对方设备 ID");
    d.item(EDIT, 222, FIELD, [244, 139, 164, 20], "");
    d.item(BUTTON, 230, ACTION, [414, 139, 49, 20], "最近");
    d.item(
        STATIC,
        223,
        LABEL,
        [244, 172, 163, 14],
        "随机密码或安全密码",
    );
    d.item(BUTTON, 231, ACTION, [414, 168, 49, 17], "忘记");
    d.item(EDIT, 224, FIELD | 0x20, [244, 190, 164, 20], "");
    d.item(BUTTON, 232, ACTION, [414, 190, 49, 20], "显示");
    d.item(
        STATIC,
        225,
        LABEL,
        [244, 218, 219, 33],
        "连接成功后记住此设备的密码。",
    );
    d.item(BUTTON, 233, ACTION, [300, 255, 68, 22], "取消");
    d.item(BUTTON, 226, ACTION, [375, 255, 88, 22], "连接设备");

    d.settings_offset = true;
    // Workspace settings, including legacy control IDs used by desktop smoke tests.
    d.item(STATIC, 90, LABEL, [25, 57, 53, 13], "本机地址");
    d.item(COMBO, 10, TAB | 0x200000 | 3, [81, 53, 105, 96], "");
    d.item(EDIT, 110, TEXT | 0x2000 | 1, [191, 53, 40, 17], "47321");
    d.item(BUTTON, 11, TAB, [237, 52, 38, 19], "刷新");
    d.item(BUTTON, 48, TAB, [281, 52, 48, 19], "局域网");
    d.item(BUTTON, 47, TAB | 3, [339, 53, 128, 17], "允许局域网发现");
    d.item(STATIC, 92, LABEL, [25, 81, 55, 13], "授权模式");
    d.item(COMBO, 40, TAB | 3, [81, 78, 106, 85], "");
    d.item(
        BUTTON,
        41,
        TAB | 3,
        [197, 78, 139, 16],
        "启动与换网恢复共享",
    );
    d.item(
        BUTTON,
        46,
        TAB | 3,
        [339, 78, 122, 16],
        "允许桌面控制（键鼠）",
    );
    d.item(STATIC, 43, LABEL, [25, 102, 290, 14], "");
    d.item(BUTTON, 42, TAB, [335, 99, 68, 18], "恢复审批");
    d.item(BUTTON, 33, TAB, [409, 99, 57, 18], "解除配对");
    d.item(STATIC, 94, LABEL, [25, 125, 55, 14], "跟随应用");
    d.item(EDIT, 125, TEXT | 0x800, [81, 122, 385, 16], "");
    for (i, title) in ["接收目录", "日志文件", "测试包"].into_iter().enumerate() {
        let y = 145 + i as u16 * 21;
        d.item(STATIC, 95 + i as u16, LABEL, [25, y + 3, 55, 14], title);
        d.item(
            EDIT,
            152 + i as u16,
            TEXT | 0x800,
            [81, y, if i == 2 { 272 } else { 316 }, 16],
            "",
        );
        d.item(
            BUTTON,
            122 + i as u16,
            TAB,
            [401, y - 1, 65, 18],
            if i == 2 { "选目录…" } else { "选择…" },
        );
    }
    d.item(BUTTON, 127, TAB, [358, 186, 39, 18], "清除");
    d.item(STATIC, 50, LABEL, [25, 215, 53, 14], "设备 ID");
    d.item(EDIT, 51, TEXT | 0x800 | 1, [81, 212, 76, 17], "");
    d.item(BUTTON, 52, TAB, [161, 211, 34, 19], "复制");
    d.item(STATIC, 53, LABEL, [205, 215, 46, 14], "配对密码");
    d.item(EDIT, 54, TEXT | 0x800 | 1, [254, 212, 159, 17], "");
    d.item(BUTTON, 55, TAB, [417, 211, 49, 19], "刷新");
    d.item(BUTTON, 49, TAB | 3, [25, 235, 77, 16], "跨网直连");
    d.item(STATIC, 22, LABEL, [112, 237, 182, 14], "未配对");
    d.item(STATIC, 130, LABEL, [293, 237, 173, 15], "未连接");
    d.item(STATIC, 20, LABEL, [25, 254, 440, 33], "");
    d.item(STATIC, 21, LABEL, [25, 291, 42, 15], "");
    d.item(BUTTON, 45, TAB, [66, 288, 95, 20], "始终允许此 Mac");
    d.item(BUTTON, 31, TAB, [165, 288, 42, 20], "拒绝");
    d.item(BUTTON, 30, TAB, [212, 288, 84, 20], "允许本次调试");
    d.item(BUTTON, 32, TAB, [303, 288, 76, 20], "暂停共享");
    d.item(BUTTON, 140, ACTION, [383, 288, 83, 20], "开启调试共享");
    d.buf[8..10].copy_from_slice(&d.count.to_le_bytes());
    d.buf
}
