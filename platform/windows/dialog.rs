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
        self.words(&area);
        self.words(&[id, 0xffff, class]);
        self.text(label);
        self.words(&[0]);
        self.count += 1;
    }
}

pub fn template() -> Vec<u8> {
    let mut d = Dialog {
        buf: vec![],
        count: 0,
    };
    // WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | DS_CENTER | DS_SETFONT
    d.buf.extend(0x80ca0840u32.to_le_bytes());
    d.buf.extend(0u32.to_le_bytes());
    d.words(&[0, 0, 0, 422, 402, 0, 0]);
    d.text("OmniHand   ·   Windows 设备端");
    d.words(&[9]);
    d.text("Microsoft YaHei UI");
    d.item(STATIC, 90, LABEL, [14, 15, 46, 14], "本机地址");
    d.item(COMBO, 10, TAB | 0x200000 | 3, [64, 12, 113, 100], "");
    d.item(EDIT, 110, TEXT | 0x2000 | 1, [182, 12, 42, 15], "47321");
    d.item(BUTTON, 11, TAB, [229, 11, 39, 17], "刷新");
    d.item(STATIC, 12, LABEL | 2, [270, 15, 138, 14], "已暂停");
    d.item(STATIC, 91, 0x10, [14, 38, 394, 1], "");
    d.item(STATIC, 92, LABEL, [14, 52, 48, 14], "授权模式");
    d.item(COMBO, 40, TAB | 3, [64, 48, 113, 80], "");
    d.item(
        BUTTON,
        41,
        TAB | 3,
        [187, 49, 134, 16],
        "打开应用时恢复共享",
    );
    d.item(BUTTON, 42, TAB, [326, 47, 82, 18], "恢复审批模式");
    d.item(STATIC, 43, LABEL, [14, 71, 394, 16], "");
    d.item(STATIC, 93, 0x10, [14, 90, 394, 1], "");
    d.item(STATIC, 94, LABEL, [14, 102, 47, 15], "跟随应用");
    d.item(
        EDIT,
        125,
        TEXT | 0x800,
        [64, 99, 344, 16],
        "等待 Mac 指定应用",
    );
    for (i, title) in ["接收目录", "日志文件"].into_iter().enumerate() {
        let y = 124 + i as u16 * 25;
        d.item(STATIC, 95 + i as u16, LABEL, [14, y + 3, 47, 15], title);
        d.item(EDIT, 152 + i as u16, TEXT | 0x800, [64, y, 259, 16], "");
        d.item(BUTTON, 122 + i as u16, TAB, [330, y - 1, 78, 18], "选择…");
    }
    d.item(STATIC, 99, LABEL, [14, 177, 47, 15], "测试包");
    d.item(EDIT, 154, TEXT | 0x800, [64, 174, 222, 16], "");
    d.item(BUTTON, 127, TAB, [290, 173, 33, 18], "清除");
    d.item(BUTTON, 124, TAB, [330, 173, 78, 18], "选目录…");
    d.item(STATIC, 131, LABEL, [14, 196, 394, 16], "");
    d.item(STATIC, 97, 0x10, [14, 220, 394, 1], "");
    d.item(STATIC, 130, LABEL, [14, 229, 395, 16], "未连接");
    d.item(STATIC, 20, LABEL, [14, 250, 394, 48], "");
    d.item(STATIC, 21, LABEL, [14, 302, 66, 15], "");
    d.item(BUTTON, 45, TAB, [88, 298, 126, 19], "始终允许此 Mac");
    d.item(BUTTON, 31, TAB, [226, 298, 67, 19], "拒绝");
    d.item(BUTTON, 30, TAB, [300, 298, 108, 19], "允许本次调试");
    d.item(STATIC, 98, 0x10, [14, 327, 394, 1], "");
    d.item(STATIC, 22, LABEL, [14, 339, 250, 17], "未配对");
    d.item(BUTTON, 33, TAB, [14, 364, 72, 21], "解除配对");
    d.item(BUTTON, 44, TAB, [91, 364, 70, 21], "操作记录");
    d.item(BUTTON, 32, TAB, [230, 364, 83, 21], "暂停共享");
    d.item(BUTTON, 140, TAB, [318, 364, 90, 21], "开启共享");
    d.buf[8..10].copy_from_slice(&d.count.to_le_bytes());
    d.buf
}
