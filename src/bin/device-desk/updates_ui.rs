use super::*;
use crate::update::{self, Release, Swap};
use std::{process::Command, sync::mpsc};

enum Response {
    Checked(Option<Release>, bool),
    Download(Release, Vec<u8>),
}
#[derive(Default)]
pub(super) struct Updates {
    task: Option<mpsc::Receiver<Result<Response>>>,
    ready: Option<Release>,
    pub(super) installed: Option<Swap>,
}

impl Desk {
    fn update_label(&self, msg: &str) {
        self.set(56, &format!("v{}   ·   {msg}", env!("CARGO_PKG_VERSION")));
    }
    fn run_update(&mut self, msg: &str, job: impl FnOnce() -> Result<Response> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        if unsafe { SetTimer(self.hwnd, 4, 250, None) } == 0 {
            self.update_label("无法启动检查，请重试");
            return;
        }
        self.updates.task = Some(rx);
        self.enable(57, false);
        self.update_label(msg);
        let _ = std::thread::Builder::new()
            .name("official-update".into())
            .spawn(move || {
                let _ = tx.send(job());
            });
    }
    pub(super) fn auto_check(&mut self) {
        if self.closing || self.updates.task.is_some() || self.updates.ready.is_some() {
            return;
        }
        self.set(57, "检查更新");
        self.run_update("正在检查更新…", || {
            Ok(Response::Checked(update::check()?, false))
        });
    }
    fn can_update(&self) -> bool {
        !self.closing
            && !self.assist.busy()
            && !self.stopping
            && !self.revoking
            && self.queue.is_empty()
            && self.lan_task.is_none()
            && self.running.is_empty()
            && self.activity[2] == 0
    }
    pub(super) fn click_update(&mut self) {
        if self.updates.task.is_some() || self.closing {
            return;
        }
        let Some(r) = self.updates.ready.clone() else {
            self.set(57, "检查更新");
            self.run_update("正在检查更新…", || {
                Ok(Response::Checked(update::check()?, true))
            });
            return;
        };
        if !self.can_update() {
            self.update_label("请等传输、测试或审批结束后更新");
            return;
        }
        let text = format!(
            "从 omnihand.tanyarc.com 下载 v{} 并重启？\r\n\r\n将断开当前连接，备份旧程序并保留配对和设置。",
            r.version
        );
        if unsafe {
            MessageBoxW(
                self.hwnd,
                wide(&text).as_ptr(),
                wide("更新 OmniHand").as_ptr(),
                MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
            )
        } == IDYES
        {
            self.run_update("正在下载和校验…", move || {
                let data = r.download()?;
                Ok(Response::Download(r, data))
            });
        }
    }
    pub(super) fn poll_update(&mut self) {
        let Some(task) = self.updates.task.as_ref() else {
            return;
        };
        let response = match task.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("更新任务中断")),
        };
        unsafe {
            KillTimer(self.hwnd, 4);
        }
        self.updates.task = None;
        if self.closing {
            return;
        }
        self.enable(57, true);
        match response {
            Ok(Response::Checked(None, _)) => self.update_label("已是最新版本"),
            Ok(Response::Checked(Some(r), manual)) => {
                self.update_label(&format!("发现新版本 v{}", r.version));
                self.set(57, "立即更新");
                self.updates.ready = Some(r);
                if manual {
                    self.click_update();
                }
            }
            Ok(Response::Download(r, data)) => {
                if !self.can_update() {
                    self.update_label("有任务进行中，本次更新已取消");
                    return;
                }
                match std::env::current_exe()
                    .map_err(anyhow::Error::from)
                    .and_then(|target| Swap::install(&target, &r, &data))
                {
                    Ok(swap) => {
                        self.updates.installed = Some(swap);
                        self.update_label("更新完成，正在重启…");
                        self.close();
                        if self.job.is_none() {
                            self.tick();
                        }
                    }
                    Err(e) => self.update_error(e),
                }
            }
            Err(e) => self.update_error(e),
        }
    }
    fn update_error(&mut self, e: anyhow::Error) {
        self.updates.ready = None;
        self.set(57, "重新检查");
        self.update_label("更新失败，详见操作记录");
        self.log(format!("更新失败：{e:#}"));
        self.render();
    }
}

pub(super) fn restart(swap: Swap) {
    let result = swap.restart(|file| {
        let mut child = Command::new(file).spawn()?;
        for _ in 0..15 {
            std::thread::sleep(Duration::from_millis(100));
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "新版启动异常");
                break;
            }
        }
        Ok(())
    });
    if let Err(err) = result {
        unsafe {
            MessageBoxW(
                null_mut(),
                wide(&format!("{err:#}")).as_ptr(),
                wide("OmniHand 更新").as_ptr(),
                MB_ICONERROR,
            );
        }
    }
}
