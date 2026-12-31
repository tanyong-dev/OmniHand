use super::*;
use device_lab::pairing::signal::assist::Input;
use std::sync::mpsc::SyncSender;
use windows_sys::Win32::{Graphics::Gdi::*, UI::Input::KeyboardAndMouse::*};

pub struct Frame {
    w: i32,
    h: i32,
    bgra: Vec<u8>,
}
impl Frame {
    pub fn decode(data: &[u8]) -> Result<Self> {
        let mut decoder = jpeg_decoder::Decoder::new(data);
        decoder.set_max_decoding_buffer_size(1920 * 1920 * 3);
        decoder.read_info()?;
        let info = decoder.info().context("画面无效")?;
        ensure!(
            matches!(info.pixel_format, jpeg_decoder::PixelFormat::RGB24)
                && (1..=1920).contains(&info.width)
                && (1..=1920).contains(&info.height),
            "画面规格无效"
        );
        let rgb = decoder.decode()?;
        ensure!(
            rgb.len() == info.width as usize * info.height as usize * 3,
            "画面不完整"
        );
        let mut bgra = Vec::with_capacity(rgb.len() / 3 * 4);
        for c in rgb.chunks_exact(3) {
            bgra.extend([c[2], c[1], c[0], 255]);
        }
        Ok(Self {
            w: info.width.into(),
            h: info.height.into(),
            bgra,
        })
    }
}
struct Viewer {
    hwnd: HWND,
    frame: Frame,
    input: SyncSender<Input>,
    start: Option<(u16, u16)>,
    last_move: Instant,
}
thread_local! {static VIEW:RefCell<Option<Viewer>>=const {RefCell::new(None)};}
pub fn close() {
    let view = VIEW.with(|cell| cell.borrow_mut().take());
    if let Some(v) = view {
        unsafe {
            DestroyWindow(v.hwnd);
        }
    }
}
pub fn display(frame: Frame, input: SyncSender<Input>) -> Result<()> {
    let old = VIEW.with(|cell| cell.borrow().as_ref().map(|v| v.hwnd));
    let hwnd = if let Some(h) = old {
        h
    } else {
        unsafe {
            let name = wide("OmniHand.RemoteDesktop");
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(window),
                lpszClassName: name.as_ptr(),
                hInstance: instance,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                style: CS_HREDRAW | CS_VREDRAW,
                ..Default::default()
            };
            RegisterClassW(&class);
            let h = CreateWindowExW(
                0,
                name.as_ptr(),
                wide("OmniHand   ·   远程桌面     关闭窗口断开连接").as_ptr(),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                1024,
                680,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            ensure!(!h.is_null(), "无法打开远程桌面");
            h
        }
    };
    VIEW.with(|cell| {
        let mut view = cell.borrow_mut();
        if let Some(v) = view.as_mut() {
            v.frame = frame
        } else {
            *view = Some(Viewer {
                hwnd,
                frame,
                input,
                start: None,
                last_move: Instant::now(),
            })
        }
    });
    unsafe {
        if old.is_none() {
            ShowWindow(hwnd, SW_SHOW);
        }
        InvalidateRect(hwnd, null(), 0);
    }
    Ok(())
}
impl Viewer {
    fn area(&self) -> (RECT, i32, i32, i32, i32) {
        let mut r = RECT::default();
        unsafe {
            GetClientRect(self.hwnd, &mut r);
        }
        let scale =
            (r.right as f64 / self.frame.w as f64).min(r.bottom as f64 / self.frame.h as f64);
        let w = (scale * self.frame.w as f64).round() as i32;
        let h = (scale * self.frame.h as f64).round() as i32;
        (r, (r.right - w) / 2, (r.bottom - h) / 2, w, h)
    }
    fn point(&self, msg: u32, l: isize) -> Option<(u16, u16)> {
        let mut p = POINT {
            x: l as i16 as i32,
            y: (l >> 16) as i16 as i32,
        };
        if msg == WM_MOUSEWHEEL {
            unsafe {
                ScreenToClient(self.hwnd, &mut p);
            }
        }
        let (_, x, y, w, h) = self.area();
        if !(x..x + w).contains(&p.x) || !(y..y + h).contains(&p.y) {
            return None;
        }
        Some((
            ((p.x - x) as i64 * 65536 / w as i64) as u16,
            ((p.y - y) as i64 * 65536 / h as i64) as u16,
        ))
    }
    fn paint(&self) {
        let (r, x, y, w, h) = self.area();
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(self.hwnd, &mut ps);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: self.frame.w,
                    biHeight: -self.frame.h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            SetStretchBltMode(dc, HALFTONE);
            StretchDIBits(
                dc,
                x,
                y,
                w,
                h,
                0,
                0,
                self.frame.w,
                self.frame.h,
                self.frame.bgra.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            ExcludeClipRect(dc, x, y, x + w, y + h);
            FillRect(dc, &r, GetStockObject(BLACK_BRUSH));
            EndPaint(self.hwnd, &ps);
        }
    }
    fn send(&self, event: Input) {
        let _ = self.input.try_send(event);
    }
    fn message(&mut self, msg: u32, w: usize, l: isize) -> bool {
        match msg {
            WM_PAINT => self.paint(),
            WM_ERASEBKGND => {}
            WM_LBUTTONDOWN => {
                self.start = self.point(msg, l);
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            WM_LBUTTONUP => {
                unsafe {
                    ReleaseCapture();
                }
                if let (Some((x, y)), Some((to_x, to_y))) = (self.start.take(), self.point(msg, l))
                {
                    self.send(if x.abs_diff(to_x) < 220 && y.abs_diff(to_y) < 220 {
                        Input::Click { x, y }
                    } else {
                        Input::Drag { x, y, to_x, to_y }
                    })
                }
            }
            WM_KILLFOCUS | WM_CAPTURECHANGED => self.start = None,
            WM_MOUSEMOVE | WM_RBUTTONDOWN | WM_MOUSEWHEEL => {
                if let Some((x, y)) = self.point(msg, l) {
                    if msg == WM_MOUSEWHEEL {
                        self.send(Input::Wheel {
                            x,
                            y,
                            delta: ((w >> 16) as i16).clamp(-1200, 1200),
                        })
                    } else if msg == WM_RBUTTONDOWN {
                        self.send(Input::Right { x, y })
                    } else if self.start.is_none()
                        && self.last_move.elapsed() > Duration::from_millis(70)
                    {
                        self.last_move = Instant::now();
                        self.send(Input::Move { x, y })
                    }
                }
            }
            WM_KEYDOWN => {
                let vk = w as u16;
                let held = |key: u16| unsafe { GetKeyState(key as i32) < 0 };
                let mods = u8::from(held(VK_SHIFT))
                    | (u8::from(held(VK_CONTROL)) * 2)
                    | (u8::from(held(VK_MENU)) * 4);
                if matches!(vk,8|9|13|27|33..=40|46|112..=123)
                    || (mods & 6 != 0 && (65..=90).contains(&vk))
                {
                    self.send(Input::Key { vk, mods })
                }
            }
            WM_CHAR => {
                if let Some(c) = char::from_u32(w as u32)
                    && !c.is_control()
                {
                    self.send(Input::Text {
                        text: c.to_string(),
                    });
                }
            }
            _ => return false,
        }
        true
    }
}
unsafe extern "system" fn window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_CLOSE {
        VIEW.with(|cell| {
            cell.borrow_mut().take();
        });
        unsafe {
            DestroyWindow(hwnd);
        }
        return 0;
    }
    if VIEW.with(|cell| {
        cell.try_borrow_mut()
            .ok()
            .and_then(|mut slot| {
                slot.as_mut()
                    .map(|v| v.hwnd == hwnd && v.message(msg, w, l))
            })
            .unwrap_or(false)
    }) {
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}
pub fn opened() -> bool {
    VIEW.with(|cell| cell.borrow().is_some())
}
