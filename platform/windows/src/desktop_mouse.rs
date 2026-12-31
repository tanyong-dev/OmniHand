//! Native mouse input for the host-enabled desktop session. Window input stays
//! on its own HWND-scoped path. No global hooks, service or elevated token.
use super::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, PartialEq)]
pub enum DesktopAction {
    Move,
    Click,
    Right,
    Wheel(i16),
    Begin,
    Drag,
    End,
    Cancel,
}

pub struct DesktopMouse {
    geometry: [i32; 5],
    held: Option<Instant>,
}

fn mouse(dx: i32, dy: i32, flags: u32, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                dwFlags: flags,
                mouseData: data,
                ..Default::default()
            },
        },
    }
}

fn emit(events: &[INPUT]) -> usize {
    unsafe {
        SendInput(
            events.len() as u32,
            events.as_ptr(),
            size_of::<INPUT>() as i32,
        ) as usize
    }
}

fn key(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}
impl DesktopMouse {
    fn keyboard(&self, events: &[INPUT]) -> Result<()> {
        ensure!(
            self.held.is_none() && desktop_geometry()? == self.geometry,
            "桌面不可输入"
        );
        unsafe {
            let mut pid = 0;
            let target = GetForegroundWindow();
            ensure!(
                !target.is_null()
                    && GetWindowThreadProcessId(target, &mut pid) != 0
                    && pid != std::process::id(),
                "设备端仅限本机操作"
            );
            for vk in [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN] {
                ensure!(GetAsyncKeyState(vk.into()) >= 0, "本机正在使用组合键");
            }
            ensure!(target == GetForegroundWindow(), "焦点已变化");
        }
        // Submit down and up together. If Windows accepts a prefix, only
        // release keys left down in that prefix, without replaying the input.
        let sent = emit(events);
        if sent != events.len() {
            let mut pressed = Vec::new();
            for input in &events[..sent] {
                let k = unsafe { input.Anonymous.ki };
                if k.dwFlags & KEYEVENTF_KEYUP == 0 {
                    pressed.push(key(k.wVk, k.wScan, k.dwFlags | KEYEVENTF_KEYUP));
                } else {
                    pressed.pop();
                }
            }
            if !pressed.is_empty() {
                pressed.reverse();
                emit(&pressed);
            }
            anyhow::bail!("输入未完成");
        }
        Ok(())
    }
    pub fn text(&self, text: &str) -> Result<()> {
        ensure!(
            !text.is_empty()
                && text.encode_utf16().count() <= 256
                && !text.chars().any(char::is_control),
            "文本无效"
        );
        let events: Vec<_> = text
            .encode_utf16()
            .flat_map(|unit| {
                [
                    key(0, unit, KEYEVENTF_UNICODE),
                    key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                ]
            })
            .collect();
        self.keyboard(&events)
    }
    pub fn stroke(&self, vk: u16, mods: u8) -> Result<()> {
        let modifiers = [(2, VK_CONTROL), (4, VK_MENU), (1, VK_SHIFT)];
        let mut events = Vec::with_capacity(8);
        for (mask, k) in modifiers {
            if mods & mask != 0 {
                events.push(key(k, 0, 0));
            }
        }
        let flags = if matches!(vk, 33..=40 | 45 | 46) {
            KEYEVENTF_EXTENDEDKEY
        } else {
            0
        };
        events.push(key(vk, 0, flags));
        events.push(key(vk, 0, flags | KEYEVENTF_KEYUP));
        for (mask, k) in modifiers.into_iter().rev() {
            if mods & mask != 0 {
                events.push(key(k, 0, KEYEVENTF_KEYUP));
            }
        }
        self.keyboard(&events)
    }
    pub fn new() -> Result<Self> {
        Ok(Self {
            geometry: desktop_geometry()?,
            held: None,
        })
    }
    fn release(&mut self) {
        if self.held.take().is_some() {
            emit(&[mouse(0, 0, MOUSEEVENTF_LEFTUP, 0)]);
        }
    }
    pub fn tick(&mut self) {
        if self
            .held
            .is_some_and(|t| t.elapsed() > Duration::from_secs(2))
        {
            self.release();
        }
    }
    pub fn dispatch(&mut self, x: u16, y: u16, action: DesktopAction) -> Result<()> {
        let result = self.apply(x, y, action);
        if result.is_err() {
            self.release();
        }
        result
    }
    fn apply(&mut self, x: u16, y: u16, action: DesktopAction) -> Result<()> {
        use DesktopAction::*;
        if action == Cancel {
            self.release();
            return Ok(());
        }
        ensure!(
            matches!(action, Drag | End) == self.held.is_some(),
            "拖动已结束"
        );
        let g = desktop_geometry()?;
        ensure!(g == self.geometry, "显示器布局已变更");
        let point = POINT {
            x: g[0] + ((i32::from(x) * g[2]) >> 16),
            y: g[1] + ((i32::from(y) * g[3]) >> 16),
        };
        // Gaps in multi-monitor layouts must not clamp to an unrelated screen.
        // The sharing controls remain local to the Windows user.
        unsafe {
            ensure!(
                !MonitorFromPoint(point, MONITOR_DEFAULTTONULL).is_null(),
                "位置不在显示器上"
            );
            let mut pid = 0;
            let hwnd = WindowFromPoint(point);
            ensure!(
                !hwnd.is_null()
                    && GetWindowThreadProcessId(hwnd, &mut pid) != 0
                    && pid != std::process::id(),
                "设备端仅限本机操作"
            );
            if self.held.is_none() {
                ensure!(
                    GetAsyncKeyState(VK_LBUTTON.into()) >= 0
                        && GetAsyncKeyState(VK_RBUTTON.into()) >= 0,
                    "本机正在操作"
                );
            }
        }
        let motion = mouse(
            x.into(),
            y.into(),
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            0,
        );
        let left = mouse(0, 0, MOUSEEVENTF_LEFTDOWN, 0);
        let up = mouse(0, 0, MOUSEEVENTF_LEFTUP, 0);
        let expected = match action {
            Move | Drag => emit(&[motion]) == 1,
            Begin => emit(&[motion, left]) == 2,
            End => emit(&[motion, up]) == 2,
            Click | Right => {
                let (down, release) = if action == Right {
                    (
                        mouse(0, 0, MOUSEEVENTF_RIGHTDOWN, 0),
                        mouse(0, 0, MOUSEEVENTF_RIGHTUP, 0),
                    )
                } else {
                    (left, up)
                };
                let sent = emit(&[motion, down, release]);
                if sent == 2 {
                    emit(&[release]);
                }
                sent == 3
            }
            Wheel(n) => {
                ensure!(matches!(n,-12..=-1|1..=12), "滚轮越界");
                emit(&[
                    motion,
                    mouse(0, 0, MOUSEEVENTF_WHEEL, (i32::from(n) * 120) as u32),
                ]) == 2
            }
            Cancel => unreachable!(),
        };
        ensure!(expected, "系统未接收鼠标输入");
        self.held = matches!(action, Begin | Drag).then(Instant::now);
        Ok(())
    }
}

impl Drop for DesktopMouse {
    fn drop(&mut self) {
        self.release();
    }
}
