// Media Foundation H.264 MFTs. Poll async hardware events without blocking disconnect.
use anyhow::{Context, Result, bail, ensure};
use std::mem::ManuallyDrop;
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::{Com::CoTaskMemFree, Variant::VARIANT},
    },
    core::Interface,
};

use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
pub struct Encoder {
    manager: Option<IMFDXGIDeviceManager>,
    mft: IMFTransform,
    activation: IMFActivate,
    events: Option<IMFMediaEventGenerator>,
    need: usize,
    input: u32,
    output: u32,
    frame: i64,
    fps: i64,
    header: Vec<u8>,
}
impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.activation.ShutdownObject();
        }
    }
}
fn devices(hw: bool) -> Result<Vec<IMFActivate>> {
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };
    let flags = if hw {
        MFT_ENUM_FLAG_HARDWARE
    } else {
        MFT_ENUM_FLAG_SYNCMFT
    };
    let (mut list, mut n) = (std::ptr::null_mut(), 0);
    // The COM allocation owns n references. Move each reference into Rust before freeing the array.
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            flags | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            Some(&output),
            &mut list,
            &mut n,
        )?;
        if list.is_null() {
            return Ok(vec![]);
        }
        let devices = std::slice::from_raw_parts_mut(list, n as usize)
            .iter_mut()
            .filter_map(Option::take)
            .collect();
        CoTaskMemFree(Some(list.cast()));
        Ok(devices)
    }
}
fn sample(n: u32, bytes: Option<&[u8]>) -> Result<IMFSample> {
    ensure!(n > 0 && n <= 16 * 1024 * 1024, "invalid sample size");
    unsafe {
        let s = MFCreateSample()?;
        let b = MFCreateMemoryBuffer(n)?;
        if let Some(data) = bytes {
            ensure!(data.len() == n as usize, "invalid NV12 length");
            let mut ptr = std::ptr::null_mut();
            b.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
            b.Unlock()?;
            b.SetCurrentLength(n)?;
        }
        s.AddBuffer(&b)?;
        Ok(s)
    }
}
impl Encoder {
    pub fn new(w: u32, h: u32, fps: u32, hw: bool) -> Result<Self> {
        Self::build(w, h, fps, hw, None)
    }
    pub fn direct(w: u32, h: u32, fps: u32, manager: &IMFDXGIDeviceManager) -> Result<Self> {
        Self::build(w, h, fps, true, Some(manager))
    }
    pub fn uses_surface(&self) -> bool {
        self.manager.is_some()
    }
    fn build(
        w: u32,
        h: u32,
        fps: u32,
        hw: bool,
        manager: Option<&IMFDXGIDeviceManager>,
    ) -> Result<Self> {
        let mut last = None;
        for a in devices(hw)? {
            match Self::open(&a, w, h, fps, hw, manager) {
                Ok(enc) => return Ok(enc),
                Err(e) => {
                    last = Some(e);
                    unsafe {
                        let _ = a.ShutdownObject();
                    }
                }
            }
        }
        Err(last.unwrap_or_else(|| anyhow::anyhow!("No compatible H.264 MFT")))
    }
    fn open(
        a: &IMFActivate,
        w: u32,
        h: u32,
        fps: u32,
        hw: bool,
        manager: Option<&IMFDXGIDeviceManager>,
    ) -> Result<Self> {
        unsafe {
            let m: IMFTransform = a.ActivateObject()?;
            let attrs = m.GetAttributes()?;
            let events = if hw {
                attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                Some(m.cast::<IMFMediaEventGenerator>()?)
            } else {
                None
            };
            if let Some(mgr) = manager {
                ensure!(attrs.GetUINT32(&MF_SA_D3D11_AWARE)? != 0, "no D3D11 input");
                m.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize)?;
            }
            let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            let (mut i, mut o) = ([0], [0]);
            let _ = m.GetStreamIDs(&mut i, &mut o);
            let (input, output) = (i[0], o[0]);
            let common = |sub| {
                let mt = MFCreateMediaType()?;
                mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                mt.SetGUID(&MF_MT_SUBTYPE, &sub)?;
                mt.SetUINT64(&MF_MT_FRAME_SIZE, ((w as u64) << 32) | h as u64)?;
                mt.SetUINT64(&MF_MT_FRAME_RATE, ((fps as u64) << 32) | 1)?;
                mt.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
                mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                Ok::<_, anyhow::Error>(mt)
            };
            let out = common(MFVideoFormat_H264)?;
            out.SetUINT32(
                &MF_MT_AVG_BITRATE,
                (w * h * (if fps > 30 { 6 } else { 4 })).clamp(700_000, 12_000_000),
            )?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)?;
            let configure = || {
                if let Ok(codec) = m.cast::<ICodecAPI>() {
                    let _ = codec.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
                    let _ = codec
                        .SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &VARIANT::from(0u32));
                    let _ = codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(fps));
                }
            };
            configure();
            m.SetOutputType(output, &out, 0)?;
            let raw = common(MFVideoFormat_NV12)?;
            raw.SetUINT32(&MF_MT_DEFAULT_STRIDE, w)?;
            raw.SetUINT32(&MF_MT_SAMPLE_SIZE, w * h * 3 / 2)?;
            m.SetInputType(input, &raw, 0)?;
            configure();
            m.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            m.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self {
                mft: m,
                manager: manager.cloned(),
                activation: a.clone(),
                events,
                need: 0,
                input,
                output,
                frame: 0,
                fps: fps.into(),
                header: vec![],
            })
        }
    }
    fn output(&mut self) -> Result<Option<Vec<u8>>> {
        unsafe {
            let info = self.mft.GetOutputStreamInfo(self.output)?;
            let own = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 == 0;
            let mut out = MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: self.output,
                pSample: ManuallyDrop::new(if own {
                    Some(sample(info.cbSize.max(1024 * 1024), None)?)
                } else {
                    None
                }),
                ..Default::default()
            };
            let result = self
                .mft
                .ProcessOutput(0, std::slice::from_mut(&mut out), &mut 0);
            let s = ManuallyDrop::take(&mut out.pSample);
            drop(ManuallyDrop::take(&mut out.pEvents));
            if let Err(e) = result {
                if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT {
                    return Ok(None);
                }
                if e.code() == MF_E_TRANSFORM_STREAM_CHANGE {
                    let mt = self.mft.GetOutputAvailableType(self.output, 0)?;
                    ensure!(
                        mt.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_H264,
                        "codec changed"
                    );
                    self.mft.SetOutputType(self.output, &mt, 0)?;
                    self.header.clear();
                    return Ok(None);
                }
                return Err(e.into());
            }
            let Some(s) = s else { return Ok(None) };
            let b = s.ConvertToContiguousBuffer()?;
            let len = b.GetCurrentLength()? as usize;
            if len == 0 {
                return Ok(None);
            }
            ensure!(len <= 4 * 1024 * 1024, "frame too large");
            let mut ptr = std::ptr::null_mut();
            b.Lock(&mut ptr, None, None)?;
            let mut data = std::slice::from_raw_parts(ptr, len).to_vec();
            b.Unlock()?;
            if self.header.is_empty() {
                let mt = self.mft.GetOutputCurrentType(self.output)?;
                if let Ok(size @ 1..=65536) = mt.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) {
                    let mut bytes = vec![0; size as usize];
                    mt.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut bytes, None)?;
                    self.header = bytes;
                }
            }
            let nal = |ty: u8| {
                data.windows(4)
                    .any(|b| b[..3] == [0, 0, 1] && b[3] & 31 == ty)
            };
            if nal(5) && !nal(7) && !self.header.is_empty() {
                data.splice(0..0, self.header.iter().copied());
            }
            Ok(Some(data))
        }
    }
    pub fn push(
        &mut self,
        bytes: &[u8],
        surface: Option<&ID3D11Texture2D>,
    ) -> Result<Vec<Vec<u8>>> {
        let mut packets = vec![];
        let mut fed = false;
        let start = std::time::Instant::now();
        unsafe {
            loop {
                if start.elapsed().as_millis() > 900 {
                    bail!("MFT timeout")
                }
                if let Some(events) = &self.events {
                    match events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                        Ok(ev) => {
                            ev.GetStatus()?.ok()?;
                            let t = ev.GetType()? as i32;
                            if t == METransformNeedInput.0 {
                                self.need += 1;
                            }
                            if t == METransformHaveOutput.0
                                && let Some(p) = self.output()?
                            {
                                packets.push(p)
                            }
                            continue;
                        }
                        Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {}
                        Err(e) => return Err(e.into()),
                    }
                    if !fed && self.need == 0 {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                        continue;
                    }
                    if fed && packets.is_empty() && start.elapsed().as_millis() < 3 {
                        std::thread::yield_now();
                        continue;
                    }
                }
                if fed {
                    break;
                }
                if self.events.is_some() {
                    self.need -= 1
                }
                let s = if self.uses_surface() {
                    let tex = surface.context("missing GPU surface")?;
                    let s = MFCreateSample()?;
                    let b = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false)?;
                    b.SetCurrentLength(bytes.len() as u32)?;
                    s.AddBuffer(&b)?;
                    s
                } else {
                    sample(bytes.len() as u32, Some(bytes)).context("input sample")?
                };
                s.SetSampleTime(self.frame * 10_000_000 / self.fps)?;
                s.SetSampleDuration(10_000_000 / self.fps)?;
                self.mft.ProcessInput(self.input, &s, 0)?;
                self.frame += 1;
                fed = true;
                if self.events.is_none() {
                    while let Some(data) = self.output()? {
                        packets.push(data);
                        ensure!(packets.len() < 16, "encoder backlog")
                    }
                }
            }
        }
        Ok(packets)
    }
}
