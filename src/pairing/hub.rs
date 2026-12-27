//! A single, paired Noise transport. The route and operation are inside each
//! authenticated frame. The Windows side never accepts a client-supplied path.
use super::*;
use std::sync::Mutex;
#[cfg(unix)]
pub(super) mod mac;
pub(super) const PURPOSE: &[u8] = b"device-lab/workspace/v1";
// Performance, window, ZIP, logs and test lifecycle and app lookup can all be active.
const CHANNELS: usize = 8;
const OPEN: u8 = 1;
const READY: u8 = 2;
const DATA: u8 = 3;
const CLOSE: u8 = 4;
const PULSE: u8 = 5;
const DENIED: u8 = 6;
const TIMEOUT: Duration = Duration::from_secs(18);
struct Link {
    write: Mutex<Wire>,
    state: Mutex<Box<TransportState>>,
    socket: TcpStream,
    closed: AtomicBool,
    #[cfg(windows)]
    video: Mutex<Option<video::Offer>>,
}
impl Link {
    fn split(s: Session) -> Result<(Arc<Self>, Wire)> {
        let Transport::Direct(w, state) = s.io else {
            bail!("连接无效")
        };
        let r = Wire {
            stream: w.stream.try_clone()?,
            until: w.until,
        };
        let socket = w.stream.try_clone()?;
        let link = Arc::new(Self {
            write: Mutex::new(w),
            state: Mutex::new(state),
            socket,
            closed: AtomicBool::new(false),
            #[cfg(windows)]
            video: Mutex::new(None),
        });
        Ok((link, r))
    }
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.socket.shutdown(Shutdown::Both);
    }
    fn send(&self, id: u32, kind: u8, data: &[u8]) -> Result<()> {
        ensure!(data.len() <= MAX_REPORT, "消息过大");
        let mut plain = Vec::with_capacity(5 + data.len());
        plain.extend_from_slice(&id.to_be_bytes());
        plain.push(kind);
        plain.extend_from_slice(data);
        // Serialize sequence allocation and the matching write. Never hold
        // the Noise mutex while waiting on a socket read or write.
        let mut w = self.write.lock().map_err(|_| anyhow::anyhow!("连接中断"))?;
        ensure!(!self.closed.load(Ordering::Acquire), "连接中断");
        let mut buf = [0; MAX_FRAME];
        let n = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("连接中断"))?
            .write_message(&plain, &mut buf)?;
        w.until = Instant::now() + SETUP;
        w.send(&buf[..n]).inspect_err(|_| self.close())
    }
    fn receive(&self, r: &mut Wire) -> Result<(u32, u8, Vec<u8>)> {
        r.until = Instant::now() + TIMEOUT;
        let raw = r.recv()?;
        let mut buf = [0; MAX_FRAME];
        let n = self
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("连接中断"))?
            .read_message(&raw, &mut buf)?;
        ensure!(n >= 5, "无效通道帧");
        let id = u32::from_be_bytes(buf[..4].try_into()?);
        ensure!((id == 0) == (buf[4] == PULSE), "无效通道编号");
        Ok((id, buf[4], buf[5..n].to_vec()))
    }
}

#[cfg(any(windows, test))]
mod host {
    use super::*;
    use std::collections::HashMap;
    use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
    pub(in crate::pairing) struct Lane {
        id: u32,
        link: Arc<Link>,
        pub(in crate::pairing) stopped: Arc<AtomicBool>,
        input: Receiver<Vec<u8>>,
        done: Arc<AtomicBool>,
    }
    struct Route {
        tx: SyncSender<Vec<u8>>,
        stop: Arc<AtomicBool>,
        done: Arc<AtomicBool>,
    }
    impl Drop for Route {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
        }
    }
    impl Lane {
        #[cfg(windows)]
        pub(in crate::pairing) fn video_slot(&self) -> &Mutex<Option<video::Offer>> {
            &self.link.video
        }
        pub(in crate::pairing) fn check(&self) -> Result<()> {
            ensure!(
                !self.stopped.load(Ordering::Acquire) && !self.link.closed.load(Ordering::Acquire),
                "会话已取消"
            );
            Ok(())
        }
        pub(in crate::pairing) fn accept(self) -> Result<Session> {
            self.check()?;
            self.link.send(self.id, READY, &[])?;
            Ok(Session {
                until: Instant::now() + SETUP,
                io: Transport::Stream(self),
            })
        }
        pub(in crate::pairing) fn reject(&self, reason: &str) {
            let _ = self.link.send(self.id, DENIED, reason.as_bytes());
        }
        pub(in crate::pairing) fn send(&self, data: &[u8]) -> Result<()> {
            self.check()?;
            self.link.send(self.id, DATA, data)
        }
        pub(in crate::pairing) fn recv(&self, until: Instant) -> Result<Vec<u8>> {
            self.check()?;
            let data = self
                .input
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .context("会话断开或超时")?;
            self.check()?;
            Ok(data)
        }
    }
    impl Drop for Lane {
        fn drop(&mut self) {
            self.stopped.store(true, Ordering::Release);
            self.done.store(true, Ordering::Release);
            let _ = self.link.send(self.id, CLOSE, &[]);
        }
    }
    pub(in crate::pairing) fn serve(
        s: Session,
        end: impl Fn(),
        mut open: impl FnMut(Lane, &[u8]) -> Result<()>,
    ) -> Result<()> {
        let (link, mut r) = Link::split(s)?;
        let mut routes = HashMap::<u32, Route>::new();
        let mut last = 0;
        let result = (|| loop {
            let (id, kind, data) = link.receive(&mut r)?;
            routes.retain(|_, v| !v.done.load(Ordering::Acquire));
            match kind {
                PULSE if data == b"end" => {
                    end();
                    return Ok(());
                }
                PULSE if data.is_empty() => link.send(0, PULSE, &[])?,
                OPEN => {
                    ensure!(id > last, "重复通道");
                    last = id;
                    if routes.len() >= CHANNELS {
                        link.send(id, DENIED, "调试通道已满".as_bytes())?;
                        continue;
                    }
                    let (tx, input) = mpsc::sync_channel(64);
                    let stop = Arc::new(AtomicBool::new(false));
                    let done = Arc::new(AtomicBool::new(false));
                    routes.insert(
                        id,
                        Route {
                            tx,
                            stop: stop.clone(),
                            done: done.clone(),
                        },
                    );
                    open(
                        Lane {
                            id,
                            link: link.clone(),
                            stopped: stop,
                            input,
                            done,
                        },
                        &data,
                    )?;
                }
                DATA => {
                    if let Some(route) = routes.get(&id) {
                        let deadline = Instant::now() + SETUP;
                        let mut frame = data;
                        loop {
                            match route.tx.try_send(frame) {
                                Ok(()) | Err(TrySendError::Disconnected(_)) => break,
                                Err(TrySendError::Full(d)) => {
                                    ensure!(Instant::now() < deadline, "通道未消费数据");
                                    frame = d;
                                    thread::sleep(Duration::from_millis(1));
                                }
                            }
                        }
                    }
                }
                CLOSE => {
                    routes.remove(&id);
                }
                _ => bail!("不支持的通道操作"),
            }
        })();
        link.close();
        drop(routes);
        result
    }
}
#[cfg(any(windows, test))]
pub(super) use host::{Lane, serve};
