// Video is subordinate to a live window lane. No new listener, no remote window handles.
use super::*;
use serde::{Deserialize, Serialize};
pub(super) const LEGACY: &[u8] = b"device-lab/video/h264/v1";
pub(super) const SCOPE: &[u8] = b"device-lab/video/h264/v2";
const MAX_PACKET: usize = 5 * 1024 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    ticket: String,
    edge: u32,
    fps: u32,
}
impl Start {
    fn validate(&self) -> Result<()> {
        ensure!(
            window::valid(&self.ticket)
                && matches!(self.edge, 640 | 960 | 1280 | 1920)
                && matches!(self.fps, 30 | 60),
            "无效视频参数"
        );
        Ok(())
    }
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub size: usize,
    pub hw: bool,
    pub wgc: bool,
    #[serde(default)]
    pub gpu_conversion: bool,
    #[serde(default)]
    pub direct: bool,
    pub capture_us: u64,
    pub encode_us: u64,
    pub receive_us: u64,
    pub seq: u64,
}
impl Frame {
    #[cfg(any(windows, test))]
    fn wire(&self, legacy: bool) -> Result<Vec<u8>> {
        if !legacy {
            return Ok(serde_json::to_vec(self)?);
        }
        // 0.14 controllers reject unknown header fields.
        let mut v = serde_json::to_value(self)?;
        let map = v.as_object_mut().context("invalid frame")?;
        map.remove("direct");
        map.remove("gpu_conversion");
        Ok(serde_json::to_vec(&v)?)
    }
    fn check(&self, seq: u64, edge: u32) -> Result<()> {
        ensure!(
            self.seq == seq
                && (4..=MAX_PACKET).contains(&self.size)
                && self.width.max(self.height) <= edge
                && (64..=1080).contains(&self.width.min(self.height))
                && (self.width | self.height) & 1 == 0,
            "无效视频帧"
        );
        Ok(())
    }
}
#[cfg(windows)]
pub(super) struct Offer {
    pub id: String,
    pub source: device_window::video::Source,
    pub stop: Arc<AtomicBool>,
    pub created: Instant,
}
#[cfg(windows)]
pub(super) fn host(lane: hub::Lane, legacy: bool) -> Result<()> {
    let mut s = lane.accept()?;
    let req: Start = serde_json::from_slice(&s.recv()?)?;
    req.validate()?;
    let Transport::Stream(parent) = &s.io else {
        bail!("需要已授权窗口")
    };
    let offer = parent
        .video_slot()
        .lock()
        .unwrap()
        .take()
        .context("窗口已结束")?;
    ensure!(
        offer.id == req.ticket
            && offer.created.elapsed() < SETUP
            && !offer.stop.load(Ordering::Acquire),
        "窗口已变化"
    );
    let mut video = device_window::video::Video::new(offer.source, req.edge, req.fps, false)?;
    let (mut seq, mut ack) = (0u64, 0u64);
    let mut next = Instant::now();
    loop {
        if let Transport::Stream(l) = &s.io {
            l.check()?
        }
        ensure!(!offer.stop.load(Ordering::Acquire), "窗口共享已结束");
        let now = Instant::now();
        if next > now {
            thread::sleep(next - now);
        }
        next = next.max(Instant::now()) + Duration::from_nanos(1_000_000_000 / req.fps as u64);
        let (packets, capture, encode) = video.next_packets()?;
        for packet in packets {
            // At most three unacknowledged access units. Don't build a queue of stale frames.
            s.until = Instant::now() + SETUP;
            if seq - ack >= 3 {
                ack += 1;
                ensure!(s.recv()? == ack.to_be_bytes(), "视频确认已过期");
            }
            seq += 1;
            video.check()?;
            let header = Frame {
                width: video.width,
                height: video.height,
                hw: video.hardware,
                wgc: video.wgc,
                gpu_conversion: video.gpu_conversion(),
                direct: video.direct(),
                size: packet.len(),
                capture_us: capture as u64,
                encode_us: encode as u64,
                receive_us: 0,
                seq,
            };
            header.check(seq, req.edge)?;
            ensure!(!offer.stop.load(Ordering::Acquire), "窗口已结束");
            s.send(&header.wire(legacy)?)?;
            for part in packet.chunks(MAX_REPORT) {
                ensure!(!offer.stop.load(Ordering::Acquire), "窗口已结束");
                s.send(part)?;
            }
        }
    }
}

#[cfg(unix)]
pub fn consume(
    token: &str,
    addr: &str,
    edge: u32,
    fps: u32,
    ticket: impl FnOnce() -> Result<String>,
    mut render: impl FnMut(&Frame, &[u8]) -> Result<()>,
) -> Result<()> {
    // Open the feature first so old devices never receive an unfamiliar window command.
    let mut s = match hub::mac::open_token(token, addr, SCOPE) {
        Err(e) if e.to_string() == "未知操作" => hub::mac::open_token(token, addr, LEGACY)?,
        other => other?,
    };
    let start = Start {
        ticket: ticket()?,
        edge,
        fps,
    };
    start.validate()?;
    s.send(&serde_json::to_vec(&start)?)?;
    let mut data = Vec::new();
    for seq in 1u64.. {
        s.until = Instant::now() + SETUP;
        let mut info: Frame = serde_json::from_slice(&s.recv()?)?;
        info.check(seq, edge)?;
        let begin = Instant::now();
        data.clear();
        while data.len() < info.size {
            let part = s.recv()?;
            ensure!(
                part.len() == MAX_REPORT.min(info.size - data.len()),
                "视频分块损坏"
            );
            data.extend_from_slice(&part);
        }
        info.receive_us = begin.elapsed().as_micros() as u64;
        render(&info, &data)?;
        s.send(&seq.to_be_bytes())?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_video_packets() {
        let mut start = Start {
            ticket: window::identifier().unwrap(),
            edge: 1920,
            fps: 60,
        };
        assert!(start.validate().is_ok());
        start.fps = 61;
        assert!(start.validate().is_err());
        let mut f = Frame {
            seq: 1,
            size: 300,
            width: 1920,
            height: 1080,
            ..Default::default()
        };
        assert!(f.check(1, 1920).is_ok());
        let old: serde_json::Value = serde_json::from_slice(&f.wire(true).unwrap()).unwrap();
        assert!(old.get("direct").is_none() && old.get("gpu_conversion").is_none());
        let back: Frame = serde_json::from_value(old).unwrap();
        assert!(!back.direct && !back.gpu_conversion);
        assert!(f.check(2, 1920).is_err());
        assert!(f.check(1, 1280).is_err());
        f.size = MAX_PACKET + 1;
        assert!(f.check(1, 1920).is_err());
    }
}
