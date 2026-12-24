"""运行日志只写临时目录，强制中断只发生在测试子进程。"""
import faulthandler
import json
from pathlib import Path
import subprocess
import sys
import threading

import pytest

from desktoppet import APP_VERSION, runlog


@pytest.fixture
def log(tmp_path, monkeypatch):
    monkeypatch.setattr(runlog, "directory", lambda: tmp_path)
    return runlog.RunLog()


def rows(log):
    return [json.loads(line) for line in log.path.read_bytes().splitlines()]


def test_abrupt_stop_detected_once(log):
    result = subprocess.run([sys.executable, "-B", "-c", """
import os, sys
from pathlib import Path
from desktoppet import runlog
runlog.directory = lambda: Path(sys.argv[1])
log = runlog.RunLog()
with log.monitor():
    log.heartbeat()
    os._exit(17)
""", str(log.path.parent)], timeout=15)
    assert result.returncode == 17
    last = rows(log)[-1]
    assert last["event"] == "heartbeat" and last["version"] == APP_VERSION
    for _ in range(2):
        with log.monitor():
            log.record("exit", code=0)
    warning, = (r for r in rows(log) if r["event"] == "previous_incomplete")
    assert warning["last_time"] == last["time"]
    assert warning["last_pid"] == last["pid"]
    assert warning["last_event"] == "heartbeat"


def test_hooks_capture_stacks_and_restore_even_after_failure(log, monkeypatch):
    callbacks = []
    monkeypatch.setattr(sys, "excepthook", lambda *args: callbacks.append("sys"))
    monkeypatch.setattr(threading, "excepthook", lambda args: callbacks.append("thread"))
    hooks = sys.excepthook, threading.excepthook
    enabled = faulthandler.is_enabled()

    def fail():
        raise ValueError("sensitive text")

    with pytest.raises(ValueError, match="sensitive text"), log.monitor():
        try:
            fail()
        except ValueError:
            sys.excepthook(*sys.exc_info())
        worker = threading.Thread(target=fail)
        worker.start()
        worker.join()
        fail()
    assert callbacks == ["sys", "thread"]
    assert hooks == (sys.excepthook, threading.excepthook)
    assert faulthandler.is_enabled() == enabled
    errors = [r for r in rows(log) if r["event"] == "exception"]
    assert [r["source"] for r in errors] == ["callback", "thread", "main"]
    for err in errors:
        assert err["error"] == "ValueError"
        assert err["stack"][-1]["function"] == "fail"
        assert err["stack"][-1]["file"] == Path(__file__).name
    assert b"sensitive text" not in log.path.read_bytes()
    assert not any(r["event"] == "exit" for r in rows(log))


def test_native_fault_stream_and_archive(log):
    # 独立解释器没有 pytest 预装的 faulthandler，不打断当前测试进程。
    subprocess.run([sys.executable, "-B", "-c", """
import faulthandler, sys
from pathlib import Path
from desktoppet import runlog
runlog.directory = lambda: Path(sys.argv[1])
faulthandler.disable()
log = runlog.RunLog()
with log.monitor():
    assert faulthandler.is_enabled()
    with (runlog.directory() / 'fault.log').open('ab') as out:
        faulthandler.dump_traceback(file=out)
assert not faulthandler.is_enabled()
with log.monitor():
    log.record('exit', code=0)
""", str(log.path.parent)], check=True, timeout=15)
    assert b"<module>" in log.path.with_name("fault.previous.log").read_bytes()
    assert not log.path.with_name("fault.log").read_bytes()
    assert any(r["event"] == "previous_fault" for r in rows(log))


def test_failure_to_write_is_nonfatal(log, monkeypatch):
    log.path.write_bytes(b"not a directory")
    monkeypatch.setattr(runlog, "directory", lambda: log.path)
    blocked = runlog.RunLog()
    with blocked.monitor():
        blocked.heartbeat()
        blocked.record("exit", code=0)
    assert log.path.read_bytes() == b"not a directory"


def test_truncated_tail_does_not_hide_previous_heartbeat(log):
    log.heartbeat()
    with log.path.open("ab") as out:
        out.write(b'{"time":')
    with log.monitor():
        log.record("exit", code=0)
    lines = log.path.read_bytes().splitlines()
    assert json.loads(lines[2])["event"] == "start"
    assert json.loads(lines[3])["last_event"] == "heartbeat"
    assert json.loads(lines[-1])["event"] == "exit"


def test_runtime_log_size_is_bounded(log, monkeypatch):
    monkeypatch.setattr(runlog, "MAX_BYTES", 512)
    for _ in range(25):
        log.heartbeat()
    assert sorted(p.name for p in log.path.parent.iterdir()) == ["runtime.jsonl", "runtime.jsonl.1"]
    assert all(0 < p.stat().st_size <= 512 for p in log.path.parent.iterdir())
    assert rows(log)[-1]["event"] == "heartbeat"
