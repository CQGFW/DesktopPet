"""本地运行记录。只有取得单实例锁的主进程才接管异常钩子和写日志。"""
import faulthandler
import json
import os
import sys
import threading
import time
import traceback
from contextlib import contextmanager
from datetime import datetime
from pathlib import Path

from . import APP_VERSION

HEARTBEAT_MS = 60_000
MAX_BYTES = 1024 * 1024


def directory():
    return Path(os.environ.get("LOCALAPPDATA") or Path.home()) / "DesktopPet" / "logs"


def _timestamp(seconds=None):
    dt = datetime.now() if seconds is None else datetime.fromtimestamp(seconds)
    return dt.astimezone().isoformat(timespec="seconds")


def _last_record(path):
    """尾行可能因意外中断而不完整。只读末尾一小段，跳过损坏的行。"""
    try:
        with path.open("rb") as stream:
            stream.seek(max(0, stream.seek(0, os.SEEK_END) - 65536))
            for line in reversed(stream.read().splitlines()):
                try:
                    row = json.loads(line)
                except (ValueError, RecursionError):
                    continue
                if isinstance(row, dict) and all(k in row for k in ("event", "time", "pid")):
                    return row
    except OSError:
        pass
    return None


class RunLog:
    def __init__(self):
        self.path = directory() / "runtime.jsonl"
        self.started = time.monotonic()
        self.lock = threading.RLock()

    def record(self, event, **fields):
        # 关闭文件即刷出 Python 缓冲。强制终止进程时仍能读到上一条心跳。
        try:
            with self.lock:
                row = dict(time=_timestamp(), pid=os.getpid(), version=APP_VERSION,
                           uptime_s=int(time.monotonic() - self.started), event=event, **fields)
                data = json.dumps(row, separators=(",", ":")).encode("ascii") + b"\n"
                if self.path.exists() and self.path.stat().st_size + len(data) > MAX_BYTES:
                    self.path.replace(self.path.with_suffix(".jsonl.1"))
                with self.path.open("ab") as stream:
                    stream.write(data)
        except OSError:
            pass  # 目录只读、磁盘满等情况不能妨碍桌宠工作

    def heartbeat(self):
        self.record("heartbeat")

    def exception(self, source, kind, tb):
        # 不保留异常正文、源码行、局部变量或绝对路径。
        frames = [{"file": os.path.basename(frame.f_code.co_filename),
                   "line": line, "function": frame.f_code.co_name}
                  for frame, line in traceback.walk_tb(tb)]
        self.record("exception", source=source, error=kind.__name__, stack=frames[-32:])

    def _start(self):
        try:
            self.path.parent.mkdir(parents=True, exist_ok=True)
            previous = _last_record(self.path)
            if self.path.exists() and self.path.stat().st_size:
                with self.path.open("rb+") as stream:
                    stream.seek(-1, os.SEEK_END)
                    if stream.read() != b"\n":
                        stream.write(b"\n")
        except OSError:
            return
        self.record("start")
        if previous and previous["event"] != "exit":
            self.record("previous_incomplete", last_time=previous["time"],
                        last_pid=previous["pid"], last_event=previous["event"])

    def _enable_faults(self):
        # faulthandler 直接写文件描述符，启用期间不可关闭或轮转该文件。
        if faulthandler.is_enabled():
            return None
        path = self.path.with_name("fault.log")
        try:
            if path.exists() and path.stat().st_size:
                when = _timestamp(path.stat().st_mtime)
                path.replace(path.with_name("fault.previous.log"))
                self.record("previous_fault", last_write=when)
            stream = path.open("ab")
            try:
                faulthandler.enable(file=stream, all_threads=True)
            except (OSError, RuntimeError, ValueError):
                stream.close()
                raise
            return stream
        except (OSError, RuntimeError, ValueError):
            self.record("fault_handler_unavailable")
            return None

    @contextmanager
    def monitor(self):
        self._start()
        stream = self._enable_faults()
        old_sys, old_thread = sys.excepthook, threading.excepthook

        def on_exception(kind, value, tb):
            self.exception("callback", kind, tb)
            old_sys(kind, value, tb)

        def on_thread(args):
            self.exception("thread", args.exc_type, args.exc_traceback)
            old_thread(args)

        sys.excepthook, threading.excepthook = on_exception, on_thread
        try:
            yield
        except BaseException as exc:
            self.exception("main", type(exc), exc.__traceback__)
            raise
        finally:
            sys.excepthook, threading.excepthook = old_sys, old_thread
            if stream is not None:
                faulthandler.disable()
                stream.close()
