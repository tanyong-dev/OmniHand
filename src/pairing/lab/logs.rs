use super::*;
use crate::MAX_REPORT;
use std::{
    io::{Read, Seek, SeekFrom},
    thread,
    time::Duration,
};
const LIMIT: Duration = Duration::from_secs(1800);
const BYTES: u64 = 32 * 1024 * 1024;
const MAX_LINE: usize = 16 * 1024;

pub(in crate::pairing) fn scope(events: bool) -> (&'static [u8], &'static str) {
    if events {
        (
            b"device-lab/log-events/v1",
            "新增日志会传到 Mac，异常时最多保存 3 份日志片段并请求已配对窗口的截图。",
        )
    } else {
        (
            b"device-lab/log-tail/v1",
            "只传输配对后追加的日志，可能包含敏感信息。",
        )
    }
}

pub fn share_logs(addr: &str, folder: &str, name: &str, events: bool) -> Result<()> {
    let path = member(&root(folder)?, name, "log")?;
    let file = File::open(&path)?;
    let (purpose, notice) = scope(events);
    eprintln!("选定日志 {path:?}");
    let suffix = if events {
        " --on-error 窗口会话编号 新目录"
    } else {
        ""
    };
    let session = pair(
        addr,
        false,
        purpose,
        notice,
        &format!("logs {addr}{suffix}"),
    )?;
    super::super::cancellable(session, |s, _| stream(s, file, || {}))
}

pub(in crate::pairing) fn stream(
    mut s: Session,
    mut file: File,
    ready: impl FnOnce(),
) -> Result<()> {
    ensure!(s.recv()? == b"start", "日志请求无效");
    let mut pos = file.seek(SeekFrom::End(0))?;
    let mut bytes = 0;
    let mut end = Instant::now() + LIMIT;
    s.until = end.min(Instant::now() + SETUP);
    s.send(b"ready")?;
    ready();
    eprintln!("正在分享新增日志，回车停止。");
    let mut data = [0u8; MAX_REPORT];
    while Instant::now() < end && bytes < BYTES {
        if !s.direct() {
            end = Instant::now() + LIMIT;
        }
        s.until = end.min(Instant::now() + SETUP);
        ensure!(s.recv()? == b"next", "日志请求无效");
        ensure!(file.metadata()?.len() >= pos, "文件已截断，请重新配对");
        let n = file.read(&mut data[..MAX_REPORT.min((BYTES - bytes) as usize)])?;
        if n == 0 {
            thread::sleep(Duration::from_millis(250));
        }
        s.send(&data[..n])?;
        pos += n as u64;
        bytes += n as u64;
    }
    eprintln!("已达日志会话限制。");
    Ok(())
}

// Process full lines across packet boundaries; escape terminal controls and
// limit memory even when a producer never sends a newline.
#[derive(Default)]
struct Lines {
    pending: Vec<u8>,
    truncated: bool,
}
impl Lines {
    fn push(&mut self, data: &[u8], emit: &mut impl FnMut(&str)) {
        for &b in data {
            if b == b'\n' {
                self.flush(emit);
            } else if self.pending.len() < MAX_LINE {
                self.pending.push(b);
            } else {
                self.truncated = true;
            }
        }
    }
    fn flush(&mut self, emit: &mut impl FnMut(&str)) {
        let text = String::from_utf8_lossy(&self.pending);
        let mut line=text.trim_end_matches('\r').chars().map(|c|
            if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{2028}'|'\u{2029}') { '�' } else { c }
        ).collect::<String>();
        if self.truncated {
            line.push_str("…[超长行已截断]");
        }
        emit(&line);
        self.pending.clear();
        self.truncated = false;
    }
}
pub fn follow(addr: &str, events: bool, mut emit: impl FnMut(&str)) -> Result<()> {
    let (purpose, notice) = scope(events);
    let session = pair(addr, true, purpose, notice, "")?;
    super::super::cancellable(session, |mut s, _| {
        s.send(b"start")?;
        ensure!(s.recv()? == b"ready", "测试机没有就绪");
        eprintln!("日志已连接，按回车停止。");
        let mut lines = Lines::default();
        let mut end = Instant::now() + LIMIT;
        let mut bytes = 0;
        while Instant::now() < end && bytes < BYTES {
            if !s.direct() {
                end = Instant::now() + LIMIT;
            }
            s.until = end.min(Instant::now() + SETUP);
            s.send(b"next")?;
            let data = s.recv()?;
            bytes += data.len() as u64;
            ensure!(bytes <= BYTES, "日志超出会话上限");
            lines.push(&data, &mut emit);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_utf8_and_controls() {
        let mut l = Lines::default();
        let mut out = vec![];
        let mut emit = |s: &str| out.push(s.to_owned());
        for byte in "进度\x1b[2J\r\n资源\u{202e}\n".as_bytes() {
            l.push(&[*byte], &mut emit);
        }
        assert_eq!(out, ["进度�[2J", "资源�"]);
    }
    #[test]
    fn overlong_line_recovers() {
        let mut l = Lines::default();
        l.push(&vec![b'a'; MAX_LINE * 2], &mut |_| unreachable!());
        assert_eq!(l.pending.len(), MAX_LINE);
        let mut out = vec![];
        l.push(b"\nok\n", &mut |s| out.push(s.to_owned()));
        assert!(out[0].ends_with("[超长行已截断]"));
        assert_eq!(out[1], "ok");
    }
}
