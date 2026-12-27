"""Isolated package, local launch, log and incident checks. No real desktop access."""
import os
import json
import hashlib
import tempfile
import time
import subprocess
import zipfile
from pathlib import Path
from session_smoke import AGENT, LAB, terminal, wait_for, code, endpoint
from window_smoke import fixture_path


def pair(af, cf):
    assert code(af) == code(cf)
    os.write(af, b"yes\n")
    os.write(cf, b"yes\n")


def bundle(root):
    folder = root / "inbox"
    folder.mkdir()
    previous = folder / "package.zip"
    previous.write_bytes(b"previous")
    path = root / "bundle.zip"
    with zipfile.ZipFile(path, "w") as archive:
        archive.writestr("payload.txt", b"fixture"*65536)
    orig = path.read_bytes()[300]
    expected = hashlib.sha256(path.read_bytes()).hexdigest().encode()
    for mode in ("decline", "modified", "abort", "ok"):
        addr = endpoint()
        with terminal(AGENT, "receive", addr, folder) as (a, af):
            wait_for(af, "device-lab send")
            with terminal(LAB, "send", addr, path) as (c, cf):
                pair(af, cf)
                assert expected in wait_for(af, "receive")
                if mode == "modified":
                    with path.open("r+b") as f:
                        f.seek(300)
                        f.write(b"!")
                if mode=="abort":
                    import signal
                    c.send_signal(signal.SIGSTOP)
                os.write(af, b"no\n" if mode == "decline" else b"receive\n")
                if mode == "abort":
                    wait_for(af, "Ctrl+C")
                    for _ in range(50):
                        if list(folder.glob("lab-*/package.part")):
                            break
                        time.sleep(.02)
                    assert list(folder.glob("lab-*/package.part"))
                    c.kill()
                if mode == "modified":
                    wait_for(af, "SHA-256 不一致")
                    with path.open("r+b") as f:
                        f.seek(300)
                        f.write(bytes([orig]))
                if mode == "ok":
                    wait_for(cf, "ZIP 已保存")
                assert (a.wait(timeout=5) == 0) == (mode=="ok")
                assert (c.wait(timeout=5) == 0) == (mode=="ok")
        assert previous.read_bytes() == b"previous"
        assert not list(folder.glob("lab-*/package.part"))
        if mode=="ok":
            saved, = folder.glob("lab-*/package.zip")
            assert saved.read_bytes()==path.read_bytes()
        else:
            assert not list(folder.glob("lab-*"))
        print("PASS transfer",mode)


def launch(root):
    name = "fixture.exe"
    path = root / name
    path.write_text("#!/bin/sh\necho stdout\necho stderr >&2\n")
    for mode in ("decline", "modified", "invalid", "ok"):
        if mode=="ok":
            path.chmod(0o700)
        with terminal(AGENT, "launch", root, name) as (p,fd):
            wait_for(fd, "launch")
            if mode=="modified":
                path.write_bytes(path.read_bytes()+b"\n")
            os.write(fd,b"no\n" if mode=="decline" else b"launch\n")
            assert (p.wait(timeout=5)==0)==(mode=="ok")
        if mode!="ok":
            assert not list(root.glob("run-*.log"))
        else:
            log, = root.glob("run-*.log")
            assert log.read_text()=="stdout\nstderr\n"
    print("PASS local launch, declined launch, failed launch, stdout, stderr")


def logs(root, sid=None):
    addr = endpoint()
    path=root/"lab.log"
    path.write_text("old private line\n")
    dest=root/"incidents"
    flag=["--on-error"] if sid else []
    params=[*flag,sid,dest] if sid else []
    with terminal(AGENT, "logs", addr, root, path.name, *flag) as (a,af):
        wait_for(af,"device-lab logs")
        with terminal(LAB,"logs",addr,*params) as (c,cf):
            pair(af,cf)
            wait_for(cf,"日志已连接")
            with path.open("ab") as f:
                f.write("first frame\nERROR WebGPU 连接中断\nERROR duplicate\nlast frame\n".encode())
            text=wait_for(cf,"已保存截图" if sid else "last frame")
            assert b"old private" not in text and b"first frame" in text
            if sid:
                png,=dest.glob("*.png")
                assert png.read_bytes().startswith(b"\x89PNG")
                log,=dest.glob("*.log")
                data=log.read_text()
                assert "first frame" in data and "last frame" in data and "old private" not in data
                assert log.stat().st_mode & 0o777==0o600
                assert dest.stat().st_mode & 0o777==0o700
            else:
                assert not dest.exists()
            os.write(cf,b"\n")
            assert c.wait(timeout=5)==0
            a.wait(timeout=5)
    print("PASS log tail, event mode =",bool(sid))


def incident(root,fixture):
    addr=endpoint()
    os.environ["LAB_TEST_ADDR"]=addr
    os.environ.pop("LAB_TEST_CLICK",None)
    with terminal(fixture,"--ignored","--nocapture","memory_fixture") as (a,af):
        wait_for(af,"device-lab window")
        with terminal(LAB,"window",addr) as (c,cf):
            pair(af,cf)
            wait_for(cf,"窗口会话")
            session,=json.loads(subprocess.check_output([LAB,"windows"]))["sessions"]
            logs(root,session["sessionId"])
            os.write(cf,b"\n")
            assert c.wait(timeout=5)==0
            a.wait(timeout=5)


if __name__=="__main__":
    fixture=fixture_path()
    with tempfile.TemporaryDirectory(dir="/tmp",prefix="dl04-") as home:
        os.environ["HOME"]=home
        root=Path(home)
        bundle(root)
        launch(root)
        logs(root)
        incident(root,fixture)
