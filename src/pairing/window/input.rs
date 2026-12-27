use super::*;

/// Coordinates are pixels in the latest PNG, never desktop coordinates.
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub frame: String,
    pub action: Gesture,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[cfg_attr(unix, derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Key {
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Space,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F5,
    F8,
    F10,
    F11,
}

#[derive(Serialize, Deserialize, Clone)]
#[cfg_attr(unix, derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Gesture {
    Click {
        x: u32,
        y: u32,
    },
    DoubleClick {
        x: u32,
        y: u32,
    },
    RightClick {
        x: u32,
        y: u32,
    },
    /// Signed vertical wheel notches. Positive scrolls up, negative down.
    Scroll {
        x: u32,
        y: u32,
        ticks: i16,
    },
    /// Short left drag within one client area.
    Drag {
        x: u32,
        y: u32,
        to_x: u32,
        to_y: u32,
    },
    /// Drag a horizontal slider from its visible thumb toward to_x. No vertical movement.
    Slider {
        x: u32,
        y: u32,
        to_x: u32,
    },
    /// Plain single-line text for the control focused at capture time.
    Text {
        text: String,
    },
    Key {
        key: Key,
    },
}
impl Gesture {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Text { text } => ensure!(
                !text.is_empty()
                    && text.encode_utf16().count() <= 256
                    && !text.chars().any(char::is_control),
                "请输入 1 至 256 个 UTF-16 单位的单行文本"
            ),
            Self::Scroll { ticks, .. } => ensure!(
                matches!(*ticks,-12..=-1|1..=12),
                "滚轮每次 1 至 12 格，向下用负数"
            ),
            Self::Slider { x, to_x, .. } => ensure!(x != to_x, "滑动距离为零"),
            Self::Drag { x, y, to_x, to_y } => {
                ensure!((x, y) != (to_x, to_y), "拖动起点与终点相同")
            }
            _ => (),
        }
        Ok(())
    }
    #[cfg(any(test, windows))]
    pub(super) fn point(&self) -> Option<(u32, u32)> {
        match *self {
            Self::Click { x, y }
            | Self::DoubleClick { x, y }
            | Self::RightClick { x, y }
            | Self::Scroll { x, y, .. }
            | Self::Slider { x, y, .. }
            | Self::Drag { x, y, .. } => Some((x, y)),
            Self::Key { .. } | Self::Text { .. } => None,
        }
    }
}

#[cfg(windows)]
impl Key {
    pub(super) fn virtual_key(self) -> u16 {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
        match self {
            Self::Enter => VK_RETURN,
            Self::Escape => VK_ESCAPE,
            Self::Tab => VK_TAB,
            Self::Backspace => VK_BACK,
            Self::Delete => VK_DELETE,
            Self::Space => VK_SPACE,
            Self::Left => VK_LEFT,
            Self::Right => VK_RIGHT,
            Self::Up => VK_UP,
            Self::Down => VK_DOWN,
            Self::Home => VK_HOME,
            Self::End => VK_END,
            Self::PageUp => VK_PRIOR,
            Self::PageDown => VK_NEXT,
            Self::F5 => VK_F5,
            Self::F8 => VK_F8,
            Self::F10 => VK_F10,
            Self::F11 => VK_F11,
        }
    }
}
