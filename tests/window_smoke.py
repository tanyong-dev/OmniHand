"""Run controller CLI + stdio MCP against a test-only in-memory Windows stand-in."""
import base64
import json
import os
from pathlib import Path
import subprocess
import tempfile
from session_smoke import BIN, LAB, code, endpoint, mcp, terminal, wait_for


def fixture_path():
    build = subprocess.check_output(["cargo", "test", "--locked", "--lib", *(["--release"] if BIN.name=="release" else []), "--no-run",
                                     "--message-format=json"])
    return next(item["executable"] for item in map(json.loads, build.splitlines())
                if item.get("executable") and item["target"]["name"] == "device_lab")


def capture(client, sid):
    resp = client.request("tools/call", dict(name="window_capture", arguments={"session_id":sid}))
    assert not resp.get("isError"), resp
    text, image = resp["content"]
    assert image["mimeType"] == "image/png"
    data = base64.b64decode(image["data"], validate=True)
    assert data.startswith(b"\x89PNG\r\n\x1a\n")
    meta = json.loads(text["text"])
    assert (meta["width"], meta["height"]) == (128, 72)
    return meta["frame"], data


def run(fixture, click):
    addr = endpoint()
    os.environ["LAB_TEST_ADDR"] = addr
    os.environ.pop("LAB_TEST_CLICK", None)
    if click:
        os.environ["LAB_TEST_CLICK"] = "yes"
    with mcp("mcp-window") as client, mcp() as metrics:
        assert client.tool("window_sessions") == {"sessions":[]}
        client.tool("window_capture", True, session_id="../foo")
        with terminal(fixture, "--ignored", "--nocapture", "memory_fixture") as (a, af):
            wait_for(af, "device-lab window")
            with terminal(LAB, "window", addr, *(["--click"] if click else [])) as (c, cf):
                assert code(af) == code(cf)
                os.write(af, b"yes\n")
                os.write(cf, b"yes\n")
                wait_for(cf, "窗口会话")
                session, = client.tool("window_sessions")["sessions"]
                assert session["canRequestClick"] == click
                sid = session["sessionId"]
                assert metrics.tool("device_sessions") == {"sessions":[]}
                assert json.loads(subprocess.check_output([LAB,"windows"]))["sessions"] == [session]
                first, data = capture(client, sid)
                path = Path.home() / f"shot{click}.png"
                second = json.loads(subprocess.check_output([LAB,"capture",sid,path]))["frame"]
                assert data == path.read_bytes() and path.stat().st_mode & 0o777 == 0o600
                assert second != first
                client.tool("window_click", True, session_id=sid, frame=first, x=5, y=6)
                frame, _ = capture(client, sid)
                hit = dict(session_id=sid, frame=frame, x=5, y=6)
                sent = client.tool("window_click", not click, **hit)
                if click:
                    assert sent["sent"]
                client.tool("window_click", True, **hit)
                frame, changed = capture(client, sid)
                assert (changed != data) == click
                r = subprocess.run([LAB, "click", sid, frame, "4", "5"], capture_output=True)
                assert (r.returncode == 0) == click
                print("PASS scope, PNG, CLI/MCP, stale ID, replay and resulting pixels, click =",click)
                os.write(af,b"\n")
                assert a.wait(timeout=5)==0
                c.wait(timeout=5)
            assert client.tool("window_sessions") == {"sessions":[]}
            assert not list((Path.home()/".device-lab").glob("*.window"))


if __name__ == "__main__":
    fixture = fixture_path()
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="dl-view-") as home:
        os.environ["HOME"] = home
        run(fixture, False)
        run(fixture, True)
