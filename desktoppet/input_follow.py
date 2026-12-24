# -*- coding: utf-8 -*-
"""输入光标跟随的数据采集：前台插入符、焦点控件与 IME 候选区域。"""
import ctypes
import ctypes.wintypes as wintypes
import threading
from collections import namedtuple
from queue import SimpleQueue

from PySide6.QtCore import QObject, QRect, Signal
from PySide6.QtWidgets import QApplication

from . import debuglog, ime, probe, uia, winapi


InputContext = namedtuple("InputContext", "caret focus candidate screen")
NativeInputContext = namedtuple("NativeInputContext", "caret focus candidate origin foreground")


class InputProbe(QObject):
    """Run serial probes off the Qt thread. Each caller waits for completion before requesting again."""

    completed = Signal(int, object)

    def __init__(self, parent):
        super().__init__(parent)
        self._requests = SimpleQueue()
        self._closed = threading.Event()
        self._thread = threading.Thread(target=self._run, name="DesktopPet input probe", daemon=True)

    def request(self, session):
        if self._closed.is_set():
            return
        if self._thread.ident is None:
            self._thread.start()
        self._requests.put(session)

    def _run(self):
        last_session = None
        try:
            while not self._closed.is_set():
                session = self._requests.get()
                if session is None or self._closed.is_set():
                    return
                if session != last_session:
                    ime.reset_cache()
                    last_session = session
                try:
                    context = query_input_context()
                except Exception:
                    debuglog.exception("InputProbe")
                    context = None
                if not self._closed.is_set():
                    try:
                        self.completed.emit(session, context)
                    except RuntimeError:
                        return  # 宿主窗口已销毁
        finally:
            uia.shutdown()

    def close(self):
        if self._closed.is_set():
            return
        self._closed.set()
        self._requests.put(None)
        # 正常退出时由工作线程清理 COM。外部提供程序卡死时，守护线程允许
        # 进程退出，未完成的原生资源交给系统回收。
        if self._thread.is_alive():
            self._thread.join(timeout=0.1)


def _qt_rect(rect, origin, ratio):
    if rect is None:
        return None
    left = round((rect.x() - origin.x()) / ratio)
    top = round((rect.y() - origin.y()) / ratio)
    right = round((rect.x() + rect.width() - origin.x()) / ratio)
    bottom = round((rect.y() + rect.height() - origin.y()) / ratio)
    return QRect(origin.x() + left, origin.y() + top,
                 max(1, right - left), max(1, bottom - top))


def to_qt_context(context):
    """Map physical pixels into the caret screen's Qt coordinates on the GUI thread."""
    if context is None or winapi.foreground_window() != context.foreground:
        return None
    # Windows 上 Qt 缩放各屏尺寸，但保留各屏原点。先按原点匹配，
    # 避免用物理坐标查询 Qt 的逻辑屏幕布局而落入屏幕之间的空隙。
    for screen in QApplication.screens():
        if screen.geometry().topLeft() == context.origin:
            ratio = screen.devicePixelRatio()
            return InputContext(_qt_rect(context.caret, context.origin, ratio),
                                _qt_rect(context.focus, context.origin, ratio),
                                _qt_rect(context.candidate, context.origin, ratio),
                                screen.availableGeometry())
    return None  # 显示器布局可能在探测期间发生变化


def query_input_context():
    """Return physical caret and exclusion rectangles, or None on failure.

    每次调用都向 probe 记录一份诊断摘要（路径、耗时、结果），供日志与菜单复制。"""
    diag = {"result": "fail", "caret_source": "none", "candidate_source": "none"}
    with probe.Timer() as total:
        context = _query(diag)
    diag["total_ms"] = total.ms
    diag.update(ime.take_probe_info())
    if context is not None:
        diag["result"] = "ok"
        diag["caret"] = _rect_tuple(context.caret)
        diag["candidate"] = _rect_tuple(context.candidate)
    probe.record_query(**diag)
    return context


def _rect_tuple(rect):
    return None if rect is None else (rect.x(), rect.y(), rect.width(), rect.height())


def _query(diag):
    if not winapi.configure():
        diag["reason"] = "winapi unavailable"
        return None
    try:
        user32 = ctypes.windll.user32
        foreground = winapi.foreground_window()
        if not foreground:
            diag["reason"] = "no foreground window"
            return None
        process_id = wintypes.DWORD()
        thread_id = user32.GetWindowThreadProcessId(
            foreground, ctypes.byref(process_id))
        if not thread_id:
            diag["reason"] = "no thread for foreground"
            return None
        diag["process"] = winapi.process_name(process_id.value)

        info = winapi.GUITHREADINFO()
        info.cbSize = ctypes.sizeof(winapi.GUITHREADINFO)
        with probe.Timer() as t:
            has_gui_info = bool(user32.GetGUIThreadInfo(thread_id, ctypes.byref(info)))
        diag["gui_ms"] = t.ms
        caret = None
        if has_gui_info and info.hwndCaret:
            caret = winapi.client_rect_to_screen(info.hwndCaret, info.rcCaret)
        if caret is not None:
            focus = winapi.window_rect(info.hwndFocus or info.hwndCaret)
            diag["caret_source"] = "guithreadinfo"
        else:
            with probe.Timer() as t:
                caret, focus = uia.input_rects(diag)
            diag["uia_caret_ms"] = t.ms
        if caret is None:
            diag["reason"] = "no caret"
            return None
        ime_hwnd = (info.hwndFocus or info.hwndCaret or foreground) if has_gui_info else foreground
        excluded_hwnds = (foreground, info.hwndFocus, info.hwndCaret)
        candidate = ime.candidate_rect(caret, ime_hwnd, excluded_hwnds, foreground)
        origin = winapi.monitor_origin(caret.center())
        if origin is None:
            diag["reason"] = "no native monitor"
            return None
        return NativeInputContext(caret, focus, candidate, origin, foreground)
    except Exception:
        diag["reason"] = "exception"
        debuglog.exception('query_input_context')
        return None
