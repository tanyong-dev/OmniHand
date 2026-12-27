//! Run only in an isolated folder on an unlocked Windows test desktop.
use super::*;
use std::process::{Child, Command, Stdio};

const LAUNCH: &str = "OmniHand fixture - launcher";
const SCENE: &str = "OmniHand fixture - scene";
unsafe fn panel(title: &str) -> HWND {
    unsafe {
        let h = CreateWindowExW(
            0,
            wide("STATIC").as_ptr(),
            wide(title).as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            180,
            180,
            400,
            260,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        );
        assert!(!h.is_null());
        SetForegroundWindow(h);
        h
    }
}
#[test]
#[ignore = "child window for application_follow"]
fn child_panel() {
    let name = std::env::var("LAB_FOLLOW_FIXTURE").unwrap();
    assert!(matches!(name.as_str(), LAUNCH | SCENE));
    unsafe {
        let h = panel(&name);
        if std::env::var_os("LAB_MINIMIZE_PROBE").is_some() {
            ShowWindow(h, SW_MINIMIZE);
        }
        let mut m = MSG::default();
        let end = Instant::now() + Duration::from_secs(15);
        while Instant::now() < end {
            while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if m.message == WM_APP + 1 && m.hwnd == h {
                    ShowWindow(h, SW_HIDE);
                    panel(SCENE);
                } else {
                    TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

struct Fixture(Child);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Fixture {
    fn new(exe: &std::path::Path, title: &str) -> Result<Self> {
        let f = Self(
            Command::new(exe)
                .args(["--ignored", "--exact", "follow::tests::child_panel"])
                .env("LAB_FOLLOW_FIXTURE", title)
                .stdout(Stdio::null())
                .spawn()?,
        );
        f.wait_window(title)?;
        Ok(f)
    }
    fn wait_window(&self, title: &str) -> Result<Selection> {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(w) = Selection::list()
                .into_iter()
                .find(|w| w.pid == self.0.id() && w.title == title)
            {
                return Ok(w);
            }
            ensure!(Instant::now() < end, "fixture timed out");
            thread::sleep(Duration::from_millis(60));
        }
    }
}
fn frame(w: &mut Window, pid: u32, title: &str) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        match w.refresh_application() {
            Ok(()) => break,
            Err(e) if Instant::now() >= end => return Err(e),
            Err(_) => thread::sleep(Duration::from_millis(60)),
        }
    }
    ensure!(w.0.pid == pid && w.0.title == title, "wrong target");
    let g = w.geometry()?;
    ensure!(!w.capture(g)?.is_empty(), "empty");
    println!("frame {pid} {title} {}x{}", g[2], g[3]);
    Ok(())
}
#[test]
#[ignore = "interactive fixture with a private copy of this test binary"]
fn application_follow() -> Result<()> {
    ensure!(interactive(), "desktop unavailable");
    let exe = std::env::current_exe()?;
    let alt = exe.with_file_name("different.exe");
    ensure!(alt.is_file(), "missing fixture copy");
    let first = Fixture::new(&exe, LAUNCH)?;
    let mut choice = first.wait_window(LAUNCH)?;
    let mut w = choice.follow(true)?;
    frame(&mut w, first.0.id(), LAUNCH)?;
    let old = w.geometry()?;
    ensure!(
        unsafe { PostMessageW(w.0.hwnd, WM_APP + 1, 0, 0) } != 0,
        "switch"
    );
    first.wait_window(SCENE)?;
    ensure!(
        w.geometry().is_err() && w.capture(old).is_err(),
        "stale geometry"
    );
    frame(&mut w, first.0.id(), SCENE)?;
    let prior = Fixture::new(&exe, SCENE)?;
    drop(first);
    ensure!(
        w.geometry().is_err() && w.refresh_application().is_err(),
        "pre-existing instance accepted"
    );
    drop(prior);
    let different = Fixture::new(&alt, SCENE)?;
    ensure!(w.refresh_application().is_err(), "wrong path accepted");
    drop(different);
    let extra = Fixture::new(&exe, SCENE)?;
    let next = Fixture::new(&exe, SCENE)?;
    ensure!(
        w.refresh_application().is_err(),
        "ambiguous instance accepted"
    );
    drop(extra);
    frame(&mut w, next.0.id(), SCENE)?;
    ensure!(
        choice.label().ends_with(&format!("PID {}", next.0.id())),
        "label"
    );
    frame(&mut choice.follow(true)?, next.0.id(), SCENE)?;
    choice.end_follow();
    drop(next);
    let _later = Fixture::new(&exe, LAUNCH)?;
    ensure!(choice.follow(true).is_err(), "continued after disconnect");
    println!(
        "PASS switch, stale frame, existing instance, different path, ambiguity, relaunch, reopen and disconnect"
    );
    Ok(())
}
