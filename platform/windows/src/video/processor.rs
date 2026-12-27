// The capture device owns both the Video Processor and the encoder's DXGI manager.
// Never reuse a submitted NV12 texture while an asynchronous MFT may still read it.
use anyhow::{Context, Result, ensure};
use std::mem::ManuallyDrop;
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{Direct3D11::*, Dxgi::Common::*},
        Media::MediaFoundation::*,
    },
    core::Interface,
};

pub(super) struct Processor {
    device: ID3D11Device,
    video: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    formats: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    output: D3D11_TEXTURE2D_DESC,
}
impl Processor {
    pub fn new(
        device: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        source: RECT,
        size: (u32, u32),
        target: (u32, u32),
        fps: u32,
    ) -> Result<Self> {
        let video: ID3D11VideoDevice = device.cast()?;
        let context: ID3D11VideoContext = ctx.cast()?;
        let (w, h) = target;
        let rate = DXGI_RATIONAL {
            Numerator: fps,
            Denominator: 1,
        };
        unsafe {
            let formats =
                video.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputWidth: size.0,
                    InputHeight: size.1,
                    OutputWidth: w,
                    OutputHeight: h,
                    InputFrameRate: rate,
                    OutputFrameRate: rate,
                    Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                })?;
            ensure!(
                formats.CheckVideoProcessorFormat(DXGI_FORMAT_B8G8R8A8_UNORM)?
                    & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32
                    != 0
                    && formats.CheckVideoProcessorFormat(DXGI_FORMAT_NV12)?
                        & D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32
                        != 0,
                "GPU NV12 unsupported"
            );
            let processor = video.CreateVideoProcessor(&formats, 0)?;
            let dest = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&source));
            context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dest));
            context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&dest));
            let output = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                ArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_NV12,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            };
            Ok(Self {
                device: device.clone(),
                video,
                context,
                formats,
                processor,
                output,
            })
        }
    }
    pub fn manager(&self) -> Result<IMFDXGIDeviceManager> {
        unsafe {
            let mt: ID3D11Multithread = self.device.cast()?;
            let _ = mt.SetMultithreadProtected(true);
            let (mut token, mut mgr) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut mgr)?;
            let mgr = mgr.context("DXGI manager")?;
            mgr.ResetDevice(&self.device, token)?;
            Ok(mgr)
        }
    }
    pub fn convert(&self, source: &ID3D11Texture2D) -> Result<ID3D11Texture2D> {
        unsafe {
            let (mut input, mut output, mut tex) = (None, None, None);
            self.video.CreateVideoProcessorInputView(
                source,
                &self.formats,
                &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut input),
            )?;
            self.device
                .CreateTexture2D(&self.output, None, Some(&mut tex))?;
            let tex = tex.context("NV12 texture")?;
            self.video.CreateVideoProcessorOutputView(
                &tex,
                &self.formats,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut output),
            )?;
            let output = output.context("output view")?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(input.context("input view")?)),
                ..Default::default()
            };
            let result = self.context.VideoProcessorBlt(
                &self.processor,
                &output,
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result?;
            Ok(tex)
        }
    }
}
