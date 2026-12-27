// A read-only source derived from a checked window, never from a network HWND.
mod capture;
mod encode;
mod processor;
use super::{Selection, Window, desktop_capture, desktop_geometry};
use anyhow::{Result, ensure};
use std::time::{Duration, Instant};
use windows::Win32::{Media::MediaFoundation::*, System::WinRT::*};

pub enum Source {
    App(Selection),
    Desktop,
}
impl Window {
    pub fn video_source(&self) -> Source {
        let i = &self.0;
        Source::App(Selection {
            tracker: Default::default(),
            handle: i.hwnd as usize,
            pid: i.pid,
            tid: i.tid,
            title: i.title.clone(),
            class: i.class.clone(),
        })
    }
}
struct Runtime;
impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            RoUninitialize();
        }
    }
}
pub struct Video {
    source: Option<Window>,
    geometry: [i32; 5],
    capture: Option<capture::Capture>,
    enc: encode::Encoder,
    pub hardware: bool,
    pub wgc: bool,
    pub width: u32,
    pub height: u32,
    fps: u32,
    pixels: Vec<u8>,
    last: Option<Instant>,
    started: Instant,
    queued: usize,
    _runtime: Runtime,
}
impl Video {
    pub fn new(src: Source, edge: u32, fps: u32, force_sw: bool) -> Result<Self> {
        ensure!(
            matches!(edge, 640 | 960 | 1280 | 1920) && matches!(fps, 30 | 60),
            "invalid profile"
        );
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                RoUninitialize();
                return Err(e.into());
            }
        }
        let runtime = Runtime;
        let source = match src {
            Source::App(app) => Some(app.open(false)?),
            Source::Desktop => None,
        };
        let g = source
            .as_ref()
            .map_or_else(desktop_geometry, Window::geometry)?;
        let scale = (edge as f64 / g[2].max(g[3]) as f64)
            .min(1.)
            .min(1080. / g[2].min(g[3]) as f64);
        let dim = |i: i32| (i as f64 * scale) as u32 & !1;
        let (w, h) = (dim(g[2]), dim(g[3]));
        ensure!(w >= 64 && h >= 64, "video area too small");
        let capture =
            capture::Capture::new(source.as_ref().map(|w| w.0.hwnd as usize), g, (w, h), fps).ok();
        let hw = (!force_sw)
            .then(|| {
                capture
                    .as_ref()
                    .and_then(|c| c.processor.as_ref())
                    .and_then(|p| p.manager().ok())
                    .and_then(|m| encode::Encoder::direct(w, h, fps, &m).ok())
                    .or_else(|| encode::Encoder::new(w, h, fps, true).ok())
            })
            .flatten();
        let hardware = hw.is_some();
        let enc = match hw {
            Some(e) => e,
            None => encode::Encoder::new(w, h, fps, false)?,
        };
        Ok(Self {
            source,
            geometry: g,
            wgc: capture.is_some(),
            capture,
            enc,
            hardware,
            width: w,
            height: h,
            fps,
            pixels: vec![0; (w * h * 3 / 2) as usize],
            last: None,
            started: Instant::now(),
            queued: 0,
            _runtime: runtime,
        })
    }
    pub fn check(&self) -> Result<()> {
        let g = self
            .source
            .as_ref()
            .map_or_else(desktop_geometry, Window::geometry)?;
        ensure!(g == self.geometry, "目标窗口或焦点已变化");
        Ok(())
    }
    pub fn gpu_conversion(&self) -> bool {
        self.capture.as_ref().is_some_and(|c| c.surface.is_some())
    }
    pub fn direct(&self) -> bool {
        self.enc.uses_surface()
    }
    pub fn next_packets(&mut self) -> Result<(Vec<Vec<u8>>, u128, u128)> {
        self.check()?;
        let t = Instant::now();
        let (w, h) = (self.width as usize, self.height as usize);
        if let Some(c) = &mut self.capture {
            match c.next(self.geometry, w, h, &mut self.pixels) {
                Ok(true) => self.last = Some(t),
                Ok(false)
                    if self
                        .last
                        .is_some_and(|at| at.elapsed() < Duration::from_millis(300))
                        && self.queued == 0 =>
                {
                    return Ok((vec![], 0, 0));
                }
                Ok(false) if self.last.is_some() => {}
                Ok(false) if self.started.elapsed().as_secs() < 1 => return Ok((vec![], 0, 0)),
                _ => {
                    self.capture = None;
                    self.wgc = false;
                }
            }
        }
        if self.capture.is_none() {
            let rgb = if let Some(win) = &self.source {
                win.capture(self.geometry)?
            } else {
                desktop_capture(self.geometry)?
            };
            nv12(
                &rgb,
                self.geometry[2] as usize * 3,
                3,
                self.geometry,
                w,
                h,
                &mut self.pixels,
            );
        }
        if !self.direct()
            && let Some(c) = self.capture.as_mut()
        {
            c.download(&mut self.pixels)?;
        }
        let capture = t.elapsed().as_micros();
        let begin = Instant::now();
        let result = self.enc.push(
            &self.pixels,
            self.capture.as_ref().and_then(|c| c.surface.as_ref()),
        );
        self.queued += 1;
        let packets = match result {
            Ok(p) if !p.is_empty() || self.queued < 12 => p,
            _ if self.direct() => {
                if let Some(c) = self.capture.as_mut() {
                    c.download(&mut self.pixels)?;
                }
                self.enc = encode::Encoder::new(self.width, self.height, self.fps, true).or_else(
                    |_| {
                        self.hardware = false;
                        encode::Encoder::new(self.width, self.height, self.fps, false)
                    },
                )?;
                self.queued = 1;
                self.enc.push(&self.pixels, None)?
            }
            _ if self.hardware => {
                self.enc = encode::Encoder::new(self.width, self.height, self.fps, false)?;
                self.hardware = false;
                self.queued = 1;
                self.enc.push(&self.pixels, None)?
            }
            _ => anyhow::bail!("H.264 编码不可用"),
        };
        self.queued = self.queued.saturating_sub(packets.len());
        self.check()?;
        Ok((packets, capture, begin.elapsed().as_micros()))
    }
}
// Scale BGRA or RGB directly to YUV 4:2:0, without creating a full-sized RGB copy.
fn nv12(data: &[u8], pitch: usize, bpp: usize, g: [i32; 5], w: usize, h: usize, buf: &mut [u8]) {
    let (luma, chroma) = buf.split_at_mut(w * h);
    let r = if bpp == 4 { 2 } else { 0 };
    let xs: Vec<_> = (0..w).map(|x| x * g[2] as usize / w * bpp).collect();
    for y in 0..h {
        let row = &data[(y * g[3] as usize / h) * pitch..];
        for (x, &offset) in xs.iter().enumerate() {
            let px = &row[offset..offset + 3];
            let (red, green, blue) = (px[r] as i32, px[1] as i32, px[2 - r] as i32);
            luma[y * w + x] = (((66 * red + 129 * green + 25 * blue + 128) >> 8) + 16) as u8;
            if (x | y) & 1 == 0 {
                let i = (y / 2) * w + x;
                chroma[i] = (((-38 * red - 74 * green + 112 * blue + 128) >> 8) + 128) as u8;
                chroma[i + 1] = (((112 * red - 94 * green - 18 * blue + 128) >> 8) + 128) as u8;
            }
        }
    }
}
