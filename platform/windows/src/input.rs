//! Input to the selected application only. No system input or cursor movement.
use super::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC, MapVirtualKeyW};

#[derive(Clone, Copy, PartialEq)]
pub enum Pointer {
    Single,
    Double,
    Right,
    Wheel(i16),
    Drag(i32, i32),
}

fn coords(p: POINT) -> Result<isize> {
    let x = i16::try_from(p.x)?;
    let y = i16::try_from(p.y)?;
    Ok(((x as u16 as u32) | ((y as u16 as u32) << 16)) as isize)
}

fn send(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> Result<()> {
    let flags = SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT | SMTO_BLOCK;
    // All messages here carry only numeric parameters, never borrowed pointers.
    ensure!(
        unsafe { SendMessageTimeoutW(hwnd, msg, wp, lp, flags, 300, null_mut()) } != 0,
        "应用未确认接收"
    );
    Ok(())
}
impl Window {
    fn owned(&self, child: HWND) -> bool {
        let mut pid = 0;
        unsafe {
            !child.is_null()
                && GetAncestor(child, GA_ROOT) == self.0.hwnd
                && GetWindowThreadProcessId(child, &mut pid) != 0
                && pid == self.0.pid
                && IsWindowEnabled(child) != 0
                && IsWindowVisible(child) != 0
        }
    }
    pub fn focused_control(&self) -> Result<usize> {
        ensure!(
            self.1 && foreground(Some(self.0.hwnd))? == self.0,
            "窗口不可输入"
        );
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            ensure!(
                GetGUIThreadInfo(self.0.tid, &mut info) != 0
                    && info.hwndActive == self.0.hwnd
                    && info.flags & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE) == 0
                    && self.owned(info.hwndFocus),
                "请先聚焦目标控件"
            );
        }
        Ok(info.hwndFocus as usize)
    }
    fn checked_focus(
        &self,
        g: [i32; 5],
        focus: Option<usize>,
        active: &dyn Fn() -> bool,
    ) -> Result<HWND> {
        let child = self.focused_control()?;
        ensure!(
            focus == Some(child) && self.geometry()? == g && active(),
            "焦点或窗口已变更"
        );
        Ok(child as HWND)
    }
    pub fn type_text(
        &self,
        g: [i32; 5],
        focus: Option<usize>,
        text: &str,
        active: &dyn Fn() -> bool,
    ) -> Result<()> {
        ensure!(
            !text.is_empty()
                && text.encode_utf16().count() <= 256
                && !text.chars().any(char::is_control),
            "文本无效"
        );
        for unit in text.encode_utf16() {
            let child = self.checked_focus(g, focus, active)?;
            ensure!(unsafe { IsWindowUnicode(child) } != 0, "控件不支持 Unicode");
            send(child, WM_CHAR, unit as usize, 1)?;
        }
        Ok(())
    }
    pub fn press(
        &self,
        g: [i32; 5],
        focus: Option<usize>,
        key: u16,
        active: &dyn Fn() -> bool,
    ) -> Result<()> {
        let child = self.checked_focus(g, focus, active)?;
        let scan = unsafe { MapVirtualKeyW(key as u32, MAPVK_VK_TO_VSC) } & 0xff;
        let flags = 1 | (scan << 16) | (u32::from(matches!(key, 0x21..=0x28 | 0x2e)) << 24);
        let down = send(child, WM_KEYDOWN, key as usize, flags as isize);
        ensure!(self.owned(child), "控件已关闭");
        let up = send(
            child,
            WM_KEYUP,
            key as usize,
            (flags | 0xc000_0000) as isize,
        );
        down.and(up)
    }
    fn hit(&self, g: [i32; 5], (x, y): (i32, i32)) -> Result<(HWND, isize, POINT)> {
        ensure!((0..g[2]).contains(&x) && (0..g[3]).contains(&y), "坐标越界");
        let mut point = POINT { x, y };
        unsafe {
            ensure!(ClientToScreen(self.0.hwnd, &mut point) != 0, "无法定位");
            let screen = point;
            let child = WindowFromPoint(point);
            ensure!(self.owned(child), "目标被遮挡或不属于当前应用");
            let mut rc = RECT::default();
            ensure!(
                ScreenToClient(child, &mut point) != 0
                    && GetClientRect(child, &mut rc) != 0
                    && (0..rc.right).contains(&point.x)
                    && (0..rc.bottom).contains(&point.y),
                "控件坐标无效"
            );
            Ok((child, coords(point)?, screen))
        }
    }
    pub fn pointer(
        &self,
        g: [i32; 5],
        start: (i32, i32),
        op: Pointer,
        active: &dyn Fn() -> bool,
    ) -> Result<()> {
        ensure!(self.1 || op == Pointer::Single, "当前连接不支持该操作");
        let check = || -> Result<()> {
            ensure!(self.geometry()? == g && active(), "窗口已变化或操作已取消");
            Ok(())
        };
        check()?;
        let (child, pos, screen) = self.hit(g, start)?;
        let point = |xy| -> Result<isize> {
            check()?;
            let (h, p, _) = self.hit(g, xy)?;
            ensure!(child == h, "鼠标已离开目标控件");
            Ok(p)
        };
        if let Pointer::Wheel(ticks) = op {
            ensure!(matches!(ticks,-12..=-1|1..=12), "滚轮参数无效");
            point(start)?;
            return send(
                child,
                WM_MOUSEWHEEL,
                ((ticks * 120) as u16 as usize) << 16,
                coords(screen)?,
            );
        }
        if let Pointer::Drag(x, y) = op {
            point((x, y))?;
        }
        let (down, up, mask) = if op == Pointer::Right {
            (WM_RBUTTONDOWN, WM_RBUTTONUP, 2)
        } else {
            (WM_LBUTTONDOWN, WM_LBUTTONUP, 1)
        };
        // Release on the original control even if a drag was interrupted.
        let stroke = |msg| -> Result<()> {
            point(start)?;
            let mut last = pos;
            let result = (|| -> Result<()> {
                send(child, msg, mask, pos)?;
                if let Pointer::Drag(x, y) = op {
                    // Give a browser a chance to acquire pointer capture before moving.
                    thread::sleep(Duration::from_millis(42));
                    let distance = (x - start.0).abs().max((y - start.1).abs());
                    let steps = ((distance + 11) / 12).clamp(6, 48).min(distance);
                    let mut prev = start;
                    for i in 1..=steps {
                        let xy = drag_point(start, (x, y), i, steps);
                        if xy == prev {
                            continue;
                        }
                        last = point(xy)?;
                        send(child, WM_MOUSEMOVE, mask, last)?;
                        prev = xy;
                        thread::sleep(Duration::from_millis(9));
                    }
                    thread::sleep(Duration::from_millis(26));
                    point((x, y))?;
                }
                Ok(())
            })();
            ensure!(self.owned(child), "控件已关闭");
            let release = send(child, up, 0, last);
            result.and(release)
        };
        if matches!(op, Pointer::Drag(..)) {
            send(child, WM_MOUSEMOVE, 0, point(start)?)?;
            thread::sleep(Duration::from_millis(24));
        }
        stroke(down)?;
        if op == Pointer::Double {
            let dbl = unsafe { GetClassLongW(child, GCL_STYLE) } & CS_DBLCLKS != 0;
            stroke(if dbl { WM_LBUTTONDBLCLK } else { down })?;
        }
        Ok(())
    }
}

// Smoothstep preserves the exact end point and starts close to the thumb.
fn drag_point(start: (i32, i32), end: (i32, i32), i: i32, steps: i32) -> (i32, i32) {
    let t = f64::from(i) / f64::from(steps);
    let ratio = t * t * (3.0 - 2.0 * t);
    let lerp = |a: i32, b: i32| a + (f64::from(b - a) * ratio).round() as i32;
    (lerp(start.0, end.0), lerp(start.1, end.1))
}
