"""Sample RSS of the isolated console fixture, not the running Mac app."""
import os
from pathlib import Path
import subprocess
import tempfile
import time

binary = Path(__file__).resolve().parents[1] / "target/release/console-test"
with tempfile.TemporaryDirectory(dir="/tmp", prefix="dl-idle-") as home:
    env = dict(os.environ, HOME=home, TMPDIR=home)
    with subprocess.Popen([binary, "idle", home], env=env, stdout=subprocess.PIPE) as ui:
        assert ui.stdout.readline().strip() == b"IDLE"
        for _ in range(3):
            time.sleep(1)
            rows = subprocess.check_output(["ps", "-axo", "pid=,ppid=,rss=,comm="], text=True)
            rss = {}
            for line in rows.splitlines():
                pid, parent, kib, name = line.split(None, 3)
                if ui.pid in (int(pid), int(parent)):
                    rss[int(pid)] = (Path(name).name, int(kib) * 1024)
            assert ui.pid in rss and len(rss) >= 3
            print("RSS bytes (includes shared mappings)", list(rss.values()),
                  "sum", sum(v for _, v in rss.values()))
        assert ui.wait(timeout=12) == 0
