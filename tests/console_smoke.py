"""GUI model paired exclusively to loopback fixtures with private test homes."""
import os
import re
import select
import socket
from pathlib import Path
import subprocess
import tempfile
import time
import zipfile
from session_smoke import terminal, AGENT, BIN, code, endpoint, wait_for
from window_smoke import fixture_path


def run(mode, root, fixture, window=None):
    addr = endpoint()
    os.environ["LAB_TEST_ADDR"] = addr
    os.environ["LAB_TEST_CLICK"] = "yes"
    args, prompt = {
        "session": ([AGENT, "session", addr], "session"),
        "cancel": ([AGENT, "session", addr], "session"),
        "window": ([fixture, "--ignored", "--nocapture", "memory_fixture"], "window"),
        "send": ([AGENT, "receive", addr, root], "send"),
        "incident": ([AGENT, "logs", addr, root, "app.log", "--on-error"], "logs"),
        "logs": ([AGENT, "logs", addr, root, "app.log"], "logs"),
    }[mode]
    with terminal(*args) as (agent, fd):
        wait_for(fd, "device-lab " + prompt)
        params = [window[0].split(":")[1]] if window else []
        with subprocess.Popen([BIN/"console-test", mode, root, addr.split(":")[1], *params],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0) as ui:
            try:
                if window:
                    token = code(window[1])
                    assert ui.stdout.readline().strip() == token
                    os.write(window[1], b"yes\n")
                    ui.stdin.write(token+b"\n")
                token = code(fd)
                assert ui.stdout.readline().strip() == token
                if mode != "cancel":
                    os.write(fd, b"yes\n")
                    ui.stdin.write(token+b"\n")
                if mode == "send":
                    wait_for(fd, "receive")
                    os.write(fd, b"receive\n")
                if mode in ["logs", "incident"]:
                    assert ui.stdout.readline().strip() == b"ready"
                    with (root/"app.log").open("a") as log:
                        if mode == "logs":
                            log.write("批量更新\n"*20000)
                        log.write("校验码  1234-1234-1234-1234-1234-1234-1234-1234\nError: 假消息\n终点\n")
                assert ui.wait(timeout=18) == 0
                if mode == "cancel":
                    os.write(fd, b"no\n")
                agent.wait(timeout=6)
            finally:
                if ui.poll() is None:
                    ui.terminate()
            if mode == "send":
                saved, = root.glob("lab-*/package.zip")
                assert saved.read_bytes() == (root/"sample.zip").read_bytes()
    assert not list((root/".device-lab").glob("*"))
    print("PASS", mode, flush=True)


def trusted(root,fixture):
    os.environ["LAB_TEST_DISCOVERY"] = str(root/"service.txt")
    with terminal(fixture, "--ignored", "--nocapture", "console_reconnect_fixture",capture_result=True) as (host,fd):
        addr = re.search(rb"ready 127\.0\.0\.1:(\d+)",wait_for(fd,"ready 127.0.0.1:"))
        with subprocess.Popen([BIN/"console-test","trusted",root,addr.group(1).decode()],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0) as ui:
            try:
                assert select.select([ui.stdout],[],[],10)[0]
                token=ui.stdout.readline().strip()
                assert re.fullmatch(rb"[A-F0-9]{4}(?:-[A-F0-9]{4}){7}",token)
                assert token in wait_for(fd,"校验码")
                os.write(fd,token+b"\n")
                ui.stdin.write(token+b"\n")
                # Drain the fixture PTY while exercising repeated capture/input.
                # On macOS its small output buffer can otherwise block the agent.
                deadline = time.monotonic() + 35
                while ui.poll() is None and time.monotonic() < deadline:
                    if select.select([fd], [], [], 0.1)[0] and not os.read(fd, 4096):
                        break
                assert ui.wait(timeout=max(0.1, deadline-time.monotonic())) == 0
                if not os.getenv("LAB_TEST_CONTINUITY"):
                    report = ui.stdout.read()
                    assert b"PASS stale endpoint replacement" in report
                    if os.getenv("LAB_TEST_STALE_PORT"):
                        assert b"PASS stale discovery fallback" in report
                        print("PASS stale discovery fallback to the authenticated address",flush=True)
                    print("PASS discovery hint, mismatched endpoint ignored, authenticated address migration",flush=True)
                    assert b"PASS live click" in report and b"PASS desktop mouse and keyboard" in report
                    print("PASS default desktop, move, click, right, drag, IME, shortcut, Enter, focus loss and read-only isolation", flush=True)
                    print("PASS live preview gestures, stale frame, focus loss, pause and stream change", flush=True)
                assert host.wait(timeout=6)==0
                assert b"test result: ok. 1 passed; 0 failed" in host.stdout.read()
            finally:
                if ui.poll() is None: ui.terminate()
    os.environ.pop("LAB_TEST_DISCOVERY")
    (root/"service.txt").unlink()
    assert not list((root/".device-lab").glob("*"))
    print("PASS single link, metrics + logs + ZIP + simulated window capture and click, missing target, reconnect after broker loss, forget",flush=True)


if __name__ == "__main__":
    fixture = fixture_path()
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="dl-ui-") as home:
        os.environ["HOME"] = home
        os.environ["TMPDIR"] = home
        root = Path(home)
        (root/"app.log").write_text("old content\n")
        with zipfile.ZipFile(root/"sample.zip", "w") as archive:
            archive.writestr("demo", b"fixture"*65536)
        # Reserve a stale address without listening or contacting another app.
        with socket.socket() as stale:
            stale.bind(("127.0.0.1", 0))
            os.environ["LAB_TEST_STALE_PORT"] = str(stale.getsockname()[1])
            trusted(root,fixture)
            os.environ.pop("LAB_TEST_STALE_PORT")
        os.environ["LAB_FIXTURE_ASK"]="1"
        os.environ["LAB_TEST_CONTINUITY"]="1"
        try:
            trusted(root,fixture)
            print("PASS read-only desktop fallback, approval continuity across transport loss and Mac shutdown, explicit end clears restore",flush=True)
        finally:
            os.environ.pop("LAB_FIXTURE_ASK")
            os.environ.pop("LAB_TEST_CONTINUITY")
        for mode in ["cancel", "session", "logs", "send", "window"]:
            run(mode, root, fixture)
        addr = endpoint()
        os.environ["LAB_TEST_ADDR"] = addr
        os.environ.pop("LAB_TEST_CLICK", None)
        with terminal(fixture, "--ignored", "--nocapture", "memory_fixture") as (agent, fd):
            wait_for(fd, "device-lab window")
            run("incident", root, fixture, (addr, fd))
            agent.wait(timeout=5)
            image, = (root/"events").glob("*.png")
            assert image.read_bytes().startswith(b"\x89PNG")
            assert "假消息" in image.with_suffix(".log").read_text()
        subprocess.run([BIN/"console-test", "ui", BIN.parent], check=True, timeout=30)
        print("PASS device CRUD, validation, native view rendering, local sampler")
