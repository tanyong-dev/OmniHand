use super::*;
use windows_sys::Win32::Graphics::Gdi::*;

const CLOUD: u32 = 0xf7f6f6;
const PAPER: u32 = 0xffffff;
const INK: u32 = 0x252322;
const MUTED: u32 = 0x736e69;
const BLUE: u32 = 0xff7a00;
const RED: u32 = 0x4337ce;
const PALE: u32 = 0xf7e7dc;
const SETTINGS: &[i32] = &[
    90, 10, 110, 11, 48, 47, 92, 40, 41, 46, 43, 42, 33, 94, 125, 95, 96, 97, 152, 153, 154, 122,
    123, 124, 127, 50, 51, 52, 53, 54, 55, 49, 22, 130, 20, 21, 45, 31, 30, 32, 140,
];

#[derive(Default)]
pub(super) struct Theme {
    pub settings: bool,
    pub connect: bool,
    pub paused: bool,
    system: Option<sysinfo::System>,
    samples: VecDeque<[f32; 2]>,
    fonts: Vec<HFONT>,
}
impl Drop for Theme {
    fn drop(&mut self) {
        unsafe {
            for font in self.fonts.drain(..) {
                DeleteObject(font);
            }
        }
    }
}
impl Desk {
    pub(super) fn show_settings(&mut self, settings: bool) {
        self.select_page(if settings { 202 } else { 201 });
    }
    pub(super) fn select_page(&mut self, page: i32) {
        self.reveal_password(false);
        self.reveal_local(false);
        let settings = page == 202;
        let connect = page == 203;
        self.theme.settings = settings;
        self.theme.connect = connect;
        let home = !settings && !connect;
        if !connect {
            self.set(224, "");
        }
        self.set(
            206,
            if settings {
                "调试配置"
            } else if connect {
                "通过 ID 连接"
            } else {
                "这台电脑"
            },
        );
        unsafe {
            let show = |id, visible: bool| {
                ShowWindow(
                    GetDlgItem(self.hwnd, id),
                    if visible { SW_SHOWNA } else { SW_HIDE },
                );
            };
            for &id in SETTINGS {
                show(id, settings);
            }
            for id in 207..=219 {
                show(id, home);
            }
            for id in [227, 228, 229, 234] {
                show(id, home);
            }
            for id in (220..=226).chain(230..=233) {
                show(id, connect);
            }
            for id in [201, 202, 203] {
                InvalidateRect(GetDlgItem(self.hwnd, id), null(), 1);
            }
            InvalidateRect(self.hwnd, null(), 1);
            let focus = if connect && !self.assist.busy() {
                222
            } else {
                page
            };
            SendMessageW(
                self.hwnd,
                WM_NEXTDLGCTL,
                GetDlgItem(self.hwnd, focus) as usize,
                1,
            );
        }
    }
    pub(super) fn monitor(&mut self) {
        if self.theme.paused {
            return;
        }
        let Some(system) = self.theme.system.as_mut() else {
            return;
        };
        system.refresh_cpu_usage();
        system.refresh_memory();
        let used = system.used_memory();
        let total = system.total_memory();
        let cpu = system.global_cpu_usage().clamp(0.0, 100.0);
        let memory = 100.0 * used as f32 / total.max(1) as f32;
        self.theme.samples.push_back([cpu, memory]);
        if self.theme.samples.len() > 6 {
            self.theme.samples.pop_front();
        }
        let cores = system.cpus().len();
        let line = format!(
            "Windows   ·   {}   ·   {} 核      内存 {:.1} / {:.1} GB",
            std::env::consts::ARCH,
            cores,
            used as f64 / 1073741824.0,
            total as f64 / 1073741824.0
        );
        if self.get(208) != line {
            self.set(208, &line);
        }
        if !self.theme.settings && !self.theme.connect {
            unsafe {
                InvalidateRect(self.hwnd, &self.area(136, 180, 576, 266), 0);
            }
        }
    }
    pub(super) fn area(&self, left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        let mut r = RECT {
            left,
            top,
            right,
            bottom,
        };
        unsafe {
            MapDialogRect(self.hwnd, &mut r);
        }
        r
    }
    pub(super) fn prepare_ui(&mut self) {
        self.assist.policy_index = device_lab::pairing::signal::assist::Share::preference();
        unsafe {
            let mut r = RECT {
                right: 4,
                bottom: 8,
                ..Default::default()
            };
            MapDialogRect(self.hwnd, &mut r);
            for (ids, height, weight) in [
                (&[200, 212][..], 10, 700),
                (&[206], 14, 700),
                (&[210, 220], 9, 600),
                (&[219, 226, 201, 202, 228, 140], 8, 600),
            ] {
                let font = CreateFontW(
                    -r.bottom * height / 8,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    5,
                    0,
                    wide("Microsoft YaHei UI").as_ptr(),
                );
                if !font.is_null() {
                    self.theme.fonts.push(font);
                    for &id in ids {
                        SendDlgItemMessageW(self.hwnd, id, WM_SETFONT, font as usize, 1);
                    }
                }
            }
            for title in [
                "每 10 分钟刷新",
                "每 24 小时刷新",
                "保持不变",
                "自定义安全密码",
            ] {
                SendDlgItemMessageW(
                    self.hwnd,
                    215,
                    CB_ADDSTRING,
                    0,
                    wide(title).as_ptr() as isize,
                );
            }
            SendDlgItemMessageW(self.hwnd, 215, CB_SETCURSEL, self.assist.policy_index, 0);
            for (id, limit) in [(216, 64), (222, 16), (224, 64)] {
                SendDlgItemMessageW(self.hwnd, id, EM_SETLIMITTEXT, limit, 0);
            }
            self.theme.system = sysinfo::System::new().ok();
            if let Some(sys) = self.theme.system.as_mut() {
                sys.refresh_cpu_usage();
            }
            SetTimer(self.hwnd, 11, 1000, None);
            self.show_settings(false);
            self.load_recent(true);
            self.init_desktop();
        }
    }
    fn draw_charts(&self, dc: HDC) {
        unsafe {
            let font = GetStockObject(DEFAULT_GUI_FONT);
            let title = SendMessageW(GetDlgItem(self.hwnd, 210), WM_GETFONT, 0, 0);
            let big = SendMessageW(GetDlgItem(self.hwnd, 206), WM_GETFONT, 0, 0);
            let label = |mut r: RECT, text: &str, face: HGDIOBJ, color: u32, align: u32| {
                SelectObject(dc, face);
                SetTextColor(dc, color);
                DrawTextW(
                    dc,
                    wide(text).as_ptr(),
                    -1,
                    &mut r,
                    align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            };
            for (idx, x, name, tint) in [(0, 136, "CPU", BLUE), (1, 360, "内存", 0xc4b000)] {
                let samples = &self.theme.samples;
                label(
                    self.area(x + 12, 187, x + 96, 203),
                    name,
                    title as _,
                    INK,
                    DT_LEFT,
                );
                let now = samples
                    .back()
                    .map_or_else(|| "—".to_owned(), |s| format!("{:.1}%", s[idx]));
                label(
                    self.area(x + 12, 202, x + 120, 223),
                    &now,
                    big as _,
                    INK,
                    DT_LEFT,
                );
                if samples.is_empty() {
                    continue;
                }
                let peak = samples.iter().map(|s| s[idx]).fold(0f32, f32::max);
                label(
                    self.area(x + 104, 204, x + 201, 221),
                    &format!("峰值  {peak:.1}%"),
                    font,
                    MUTED,
                    DT_RIGHT,
                );
                let box_ = self.area(x + 12, 226, x + 201, 257);
                SelectObject(dc, GetStockObject(DC_PEN));
                SetDCPenColor(dc, 0xf1efed);
                for i in 0..=2 {
                    let y = box_.top + (box_.bottom - box_.top) * i / 2;
                    MoveToEx(dc, box_.left, y, null_mut());
                    LineTo(dc, box_.right, y);
                }
                let line: Vec<POINT> = samples
                    .iter()
                    .enumerate()
                    .map(|(i, s)| POINT {
                        x: box_.left
                            + (box_.right - box_.left) * (6 - samples.len() + i) as i32 / 5,
                        y: box_.bottom - ((box_.bottom - box_.top) as f32 * s[idx] / 100.) as i32,
                    })
                    .collect();
                let end = *line.last().unwrap();
                if line.len() > 1 {
                    let mut fill = line.clone();
                    fill.push(POINT {
                        x: end.x,
                        y: box_.bottom,
                    });
                    fill.push(POINT {
                        x: line[0].x,
                        y: box_.bottom,
                    });
                    SelectObject(dc, GetStockObject(NULL_PEN));
                    SetDCBrushColor(dc, if idx == 0 { 0xfff3e8 } else { 0xfaf8e5 });
                    Polygon(dc, fill.as_ptr(), fill.len() as i32);
                    let pen = CreatePen(PS_SOLID, 2, tint);
                    let old = SelectObject(dc, pen);
                    Polyline(dc, line.as_ptr(), line.len() as i32);
                    SelectObject(dc, old);
                    DeleteObject(pen);
                }
                SelectObject(dc, GetStockObject(NULL_PEN));
                SetDCBrushColor(dc, tint);
                Ellipse(dc, end.x - 3, end.y - 3, end.x + 4, end.y + 4);
            }
        }
    }
    pub(super) fn paint(&self) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(self.hwnd, &mut ps);
            let saved = SaveDC(dc);
            SetBkMode(dc, TRANSPARENT as i32);
            SelectObject(dc, GetStockObject(DC_BRUSH));
            SelectObject(dc, GetStockObject(NULL_PEN));
            SetDCBrushColor(dc, PAPER);
            FillRect(dc, &ps.rcPaint, GetStockObject(DC_BRUSH));
            SetDCBrushColor(dc, CLOUD);
            let side = self.area(0, 0, 122, 354);
            FillRect(dc, &side, GetStockObject(DC_BRUSH));
            SelectObject(dc, GetStockObject(DC_PEN));
            SetDCPenColor(dc, 0xe3e1df);
            MoveToEx(dc, side.right, 0, null_mut());
            LineTo(dc, side.right, side.bottom);
            let icon = LoadIconW(GetModuleHandleW(null()), std::ptr::without_provenance(1));
            let logo = self.area(12, 13, 30, 31);
            DrawIconEx(
                dc,
                logo.left,
                logo.top,
                icon,
                logo.right - logo.left,
                logo.bottom - logo.top,
                0,
                null_mut(),
                DI_NORMAL,
            );
            let dot = self.area(136, 37, 141, 41);
            SelectObject(dc, GetStockObject(NULL_PEN));
            SetDCBrushColor(
                dc,
                if self.assist.online
                    || self.connected
                    || self.assist.viewing()
                    || self.assist.controlled()
                {
                    0x51c734
                } else {
                    0xb4aea9
                },
            );
            Ellipse(dc, dot.left, dot.top, dot.right, dot.bottom);
            SetDCBrushColor(dc, PAPER);
            SelectObject(dc, GetStockObject(DC_PEN));
            SetDCPenColor(dc, 0xeae8e6);
            let card = |left, top, right, bottom| {
                let r = self.area(left, top, right, bottom);
                RoundRect(dc, r.left, r.top, r.right, r.bottom, 26, 26);
            };
            if self.theme.settings {
                card(127, 48, 587, 318);
            } else if self.theme.connect {
                card(224, 71, 483, 295);
            } else {
                card(136, 52, 576, 155);
                card(136, 180, 350, 266);
                card(360, 180, 576, 266);
                card(136, 275, 576, 311);
                self.draw_charts(dc);
            }
            RestoreDC(dc, saved);
            EndPaint(self.hwnd, &ps);
        }
    }
    pub(super) fn button(&self, item: &DRAWITEMSTRUCT) {
        unsafe {
            let dc = item.hDC;
            let id = item.CtlID;
            let mut r = item.rcItem;
            let disabled = item.itemState & 4 != 0;
            let selected = match id {
                201 => !self.theme.settings && !self.theme.connect,
                202 => self.theme.settings,
                203 => self.theme.connect,
                _ => false,
            };
            let sidebar = matches!(id,201..=203|205|240..=244|44|57);
            let important = matches!(id, 226 | 140);
            let stop = id == 228 && (self.connected || self.assist.busy())
                || id == 219 && self.assist.controlled();
            let (bg, fg) = if disabled {
                (0xf4f0ed, 0xae9f91)
            } else if stop {
                (0xe9e8ff, RED)
            } else if important {
                (BLUE, PAPER)
            } else if selected {
                (PALE, BLUE)
            } else if id == 244 {
                (0xfceddf, BLUE)
            } else if id == 203 {
                (0xe9e7e6, INK)
            } else if sidebar {
                (CLOUD, if id == 205 { BLUE } else { INK })
            } else {
                (0xf8f4f0, INK)
            };
            let saved = SaveDC(dc);
            SelectObject(dc, GetStockObject(NULL_PEN));
            SelectObject(dc, GetStockObject(DC_BRUSH));
            SetDCBrushColor(dc, if sidebar { CLOUD } else { PAPER });
            FillRect(dc, &r, GetStockObject(DC_BRUSH));
            SetDCBrushColor(
                dc,
                if item.itemState & 1 != 0 {
                    0xdfc7ad
                } else {
                    bg
                },
            );
            RoundRect(dc, r.left, r.top, r.right, r.bottom, 14, 14);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, fg);
            let font = SendMessageW(item.hwndItem, WM_GETFONT, 0, 0);
            if font != 0 {
                SelectObject(dc, font as _);
            }
            let label = wide(&self.get(id as i32));
            DrawTextW(
                dc,
                label.as_ptr(),
                -1,
                &mut r,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            if item.itemState & 16 != 0 && item.itemState & 0x200 == 0 {
                InflateRect(&mut r, -3, -3);
                DrawFocusRect(dc, &r);
            }
            RestoreDC(dc, saved);
        }
    }
}
pub(super) fn color(dc: HDC, id: i32) -> isize {
    unsafe {
        let bg = if matches!(id, 200 | 204) {
            CLOUD
        } else {
            PAPER
        };
        SetBkColor(dc, bg);
        SetDCBrushColor(dc, bg);
        SetTextColor(
            dc,
            match id {
                200 | 206 | 212 => INK,
                210 | 220 | 216 | 222 | 224 => INK,
                12 | 227 => MUTED,
                _ => MUTED,
            },
        );
        GetStockObject(DC_BRUSH) as isize
    }
}
