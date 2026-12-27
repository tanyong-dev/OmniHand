use anyhow::{Context, Result, ensure};
use windows::{
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Dxgi::IDXGIDevice,
            Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint},
        },
        System::WinRT::{Direct3D11::*, Graphics::Capture::IGraphicsCaptureItemInterop},
    },
    core::{Interface, factory},
};

use super::processor::Processor;
pub struct Capture {
    pub processor: Option<Processor>,
    pub surface: Option<ID3D11Texture2D>,
    yuv: Option<ID3D11Texture2D>,
    _device: IDirect3DDevice,
    context: ID3D11DeviceContext,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    dev: ID3D11Device,
    read: Option<ID3D11Texture2D>,
    width: u32,
    height: u32,
    left: usize,
    top: usize,
}
impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
impl Capture {
    pub fn new(hwnd: Option<usize>, g: [i32; 5], target: (u32, u32), fps: u32) -> Result<Self> {
        ensure!(GraphicsCaptureSession::IsSupported()?, "WGC unsupported");
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // Never substitute the desktop for an application. Only expose its client rectangle.
        let (item, left, top): (GraphicsCaptureItem, i32, i32) = unsafe {
            if let Some(raw) = hwnd {
                let h = HWND(raw as _);
                let mut r = RECT::default();
                DwmGetWindowAttribute(
                    h,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&raw mut r).cast(),
                    size_of::<RECT>() as u32,
                )?;
                let item: GraphicsCaptureItem = interop.CreateForWindow(h)?;
                let size = item.Size()?;
                ensure!(
                    size.Width == r.right - r.left && size.Height == r.bottom - r.top,
                    "window bounds"
                );
                (item, g[0] - r.left, g[1] - r.top)
            } else {
                let m = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
                (interop.CreateForMonitor(m)?, 0, 0)
            }
        };
        let size = item.Size()?;
        ensure!(
            left >= 0
                && top >= 0
                && size.Width >= g[2] + left
                && size.Height >= g[3] + top
                && size.Width <= 8500
                && size.Height <= 8500,
            "crop outside frame"
        );
        if hwnd.is_none() {
            ensure!(
                size.Width == g[2] && size.Height == g[3] && g[..2] == [0, 0],
                "multiple screens"
            );
        }
        let (mut dev, mut ctx) = (None, None);
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )?;
        }
        let dev = dev.context("D3D11 unavailable")?;
        let device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dev.cast::<IDXGIDevice>()?)?.cast()? };
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        let _ = session.SetMinUpdateInterval(windows::Foundation::TimeSpan { Duration: 166667 });
        session.StartCapture()?;
        let context = ctx.context("D3D context")?;
        let processor = Processor::new(
            &dev,
            &context,
            RECT {
                left,
                top,
                right: left + g[2],
                bottom: top + g[3],
            },
            (size.Width as u32, size.Height as u32),
            target,
            fps,
        )
        .ok();
        Ok(Self {
            processor,
            surface: None,
            yuv: None,
            _device: device,
            context,
            pool,
            session,
            dev,
            read: None,
            width: size.Width as u32,
            height: size.Height as u32,
            left: left as usize,
            top: top as usize,
        })
    }

    // Only used on encoders without a compatible DXGI input. Padding is per row.
    pub fn download(&mut self, buf: &mut [u8]) -> Result<()> {
        let Some(tex) = &self.surface else {
            return Ok(());
        };
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut desc);
            if self.yuv.is_none() {
                desc.Usage = D3D11_USAGE_STAGING;
                desc.BindFlags = 0;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                self.dev.CreateTexture2D(&desc, None, Some(&mut self.yuv))?;
            }
            let read = self.yuv.as_ref().context("NV12 staging")?;
            self.context.CopyResource(read, tex);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(read, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let pitch = map.RowPitch as usize;
            let width = desc.Width as usize;
            let rows = desc.Height as usize * 3 / 2;
            let valid = pitch >= width && !map.pData.is_null() && buf.len() == width * rows;
            if valid {
                for (i, line) in buf.chunks_exact_mut(width).enumerate() {
                    std::ptr::copy_nonoverlapping(
                        map.pData.cast::<u8>().add(i * pitch),
                        line.as_mut_ptr(),
                        width,
                    );
                }
            }
            self.context.Unmap(read, 0);
            ensure!(valid, "NV12 stride")
        }
        Ok(())
    }
    pub fn next(&mut self, g: [i32; 5], w: usize, h: usize, buf: &mut [u8]) -> Result<bool> {
        let mut frame = match self.pool.TryGetNextFrame() {
            Ok(f) => f,
            Err(e) if e.code() == windows::core::HRESULT(0) => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        if let Ok(newest) = self.pool.TryGetNextFrame() {
            frame = newest
        }
        let size = frame.ContentSize()?;
        ensure!(
            size.Width as u32 == self.width && size.Height as u32 == self.height,
            "resize"
        );
        let surface = frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?;
        // The staging texture is owned by this thread. The mapped view never outlives Unmap.
        unsafe {
            let src: ID3D11Texture2D = surface.GetInterface()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            src.GetDesc(&mut desc);
            ensure!(
                desc.Width == self.width && desc.Height == self.height,
                "texture geometry"
            );
            if let Some(processor) = &self.processor {
                match processor.convert(&src) {
                    Ok(tex) => {
                        self.surface = Some(tex);
                        frame.Close()?;
                        return Ok(true);
                    }
                    Err(_) => {
                        self.surface = None;
                        self.processor = None;
                    }
                }
            }
            if self.read.is_none() {
                desc.Usage = D3D11_USAGE_STAGING;
                desc.BindFlags = 0;
                desc.MiscFlags = 0;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                self.dev
                    .CreateTexture2D(&desc, None, Some(&mut self.read))?;
            }
            let staging = self.read.as_ref().context("staging")?;
            self.context.CopyResource(staging, &src);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let pitch = map.RowPitch as usize;
            let valid = pitch >= self.width as usize * 4 && !map.pData.is_null();
            if valid {
                let data = std::slice::from_raw_parts(
                    map.pData.cast::<u8>(),
                    pitch * self.height as usize,
                );
                let offset = self.top * pitch + self.left * 4;
                super::nv12(&data[offset..], pitch, 4, g, w, h, buf);
            }
            self.context.Unmap(staging, 0);
            ensure!(valid, "invalid texture");
        }
        frame.Close()?;
        Ok(true)
    }
}
