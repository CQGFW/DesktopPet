# -*- coding: utf-8 -*-
"""UI Automation 客户端：按 vtable 偏移直接调 COM，免去 comtypes 依赖。

两个用途：前台应用不暴露 HWND 插入符时读取焦点文本范围（input_rects），
以及探测已渲染但没有可用窗口的 IME 候选条（candidate_rect）。"""
import ctypes
import ctypes.wintypes as wintypes
import os
import sys
import threading
import uuid

from PySide6.QtCore import QRect

from . import debuglog, placement

UIA_VALUE_PATTERN_ID = 10002
UIA_TEXT_PATTERN_ID = 10014
UIA_TEXT_PATTERN2_ID = 10024
UIA_EDIT_CONTROL_TYPE_ID = 50004
TEXT_UNIT_CHARACTER = 0
TEXT_RANGE_START, TEXT_RANGE_END = 0, 1
COINIT_MULTITHREADED = 0x0
RPC_E_CHANGED_MODE = -2147417850     # 0x80010106
_thread_state = threading.local()


class GUID(ctypes.Structure):
    _fields_ = [("Data1", wintypes.DWORD),
                ("Data2", wintypes.WORD),
                ("Data3", wintypes.WORD),
                ("Data4", ctypes.c_ubyte * 8)]

    @classmethod
    def parse(cls, value):
        return cls.from_buffer_copy(uuid.UUID(value).bytes_le)


_CLSID_CUIAUTOMATION = GUID.parse("ff48dba4-60ef-4201-aa87-54103eef594e")
_IID_IUIAUTOMATION = GUID.parse("30cbe57d-d9d0-452a-ab13-7ac5ac4825ee")
_IID_VALUE_PATTERN = GUID.parse("a94cd8b1-0844-4cd6-9d2d-640537ab39e9")
_IID_TEXT_PATTERN = GUID.parse("32eba289-3583-42c9-9c59-3b6d9a1e9b6a")
_IID_TEXT_PATTERN2 = GUID.parse("506a921a-fcc9-409f-b23b-37eb74106872")


def com_vtable(pointer):
    return ctypes.cast(
        pointer, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p))).contents


def com_release(pointer):
    if pointer:
        release = ctypes.WINFUNCTYPE(
            wintypes.ULONG, ctypes.c_void_p)(com_vtable(pointer)[2])
        release(pointer)


def _element_rect(element):
    bounds = wintypes.RECT()
    get_bounds = ctypes.WINFUNCTYPE(
        ctypes.c_long, ctypes.c_void_p,
        ctypes.POINTER(wintypes.RECT))(com_vtable(element)[43])
    if get_bounds(element, ctypes.byref(bounds)) < 0:
        return None
    width, height = bounds.right - bounds.left, bounds.bottom - bounds.top
    if width <= 0 or height <= 0:
        return None
    return QRect(bounds.left, bounds.top, width, height)


def _element_process_id(element):
    process_id = ctypes.c_int()
    get_process_id = ctypes.WINFUNCTYPE(
        ctypes.c_long, ctypes.c_void_p,
        ctypes.POINTER(ctypes.c_int))(com_vtable(element)[20])
    if get_process_id(element, ctypes.byref(process_id)) < 0:
        return None
    return process_id.value


def client():
    """Create a UI Automation client in the calling worker's COM apartment."""
    instance = getattr(_thread_state, "client", None)
    if instance:
        return instance
    if sys.platform != "win32":
        return None
    owns_com = False
    try:
        ole32 = ctypes.windll.ole32
        ole32.CoInitializeEx.restype = ctypes.c_long
        ole32.CoInitializeEx.argtypes = (ctypes.c_void_p, wintypes.DWORD)
        ole32.CoUninitialize.restype = None
        ole32.CoUninitialize.argtypes = ()
        hr = ole32.CoInitializeEx(None, COINIT_MULTITHREADED)
        # S_OK 和 S_FALSE 都需要配对清理。RPC_E_CHANGED_MODE 没有增加引用计数。
        if hr == RPC_E_CHANGED_MODE:
            debuglog.log("uia.client: worker is not in a COM MTA")
            return None
        if hr < 0:
            debuglog.log("uia.client: CoInitializeEx failed hr=0x%08x" % (hr & 0xFFFFFFFF))
            return None
        owns_com = True
        ole32.CoCreateInstance.restype = ctypes.c_long
        ole32.CoCreateInstance.argtypes = (
            ctypes.POINTER(GUID), ctypes.c_void_p, wintypes.DWORD,
            ctypes.POINTER(GUID), ctypes.POINTER(ctypes.c_void_p))
        instance = ctypes.c_void_p()
        hr = ole32.CoCreateInstance(
            ctypes.byref(_CLSID_CUIAUTOMATION), None, 0x1,
            ctypes.byref(_IID_IUIAUTOMATION), ctypes.byref(instance))
        if hr < 0 or not instance:
            return None
        _thread_state.client = instance
        owns_com = False   # 交由 shutdown 在同一线程释放
        return instance
    except Exception:
        debuglog.exception('uia.client')
        return None
    finally:
        if owns_com:
            ole32.CoUninitialize()


def range_rect(text_range):
    """Locate the caret at the edge of an adjacent visible character."""
    vtable = com_vtable(text_range)
    collapse = ctypes.WINFUNCTYPE(
        ctypes.c_long, ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p, ctypes.c_int)(vtable[15])
    move_endpoint = ctypes.WINFUNCTYPE(
        ctypes.c_long, ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int,
        ctypes.POINTER(ctypes.c_int))(vtable[14])

    # GetSelection 也可能返回非空选区，保持沿用其起点作为锚点。
    if collapse(text_range, TEXT_RANGE_END, text_range, TEXT_RANGE_START) < 0:
        return _expanded_range_rect(text_range, vtable)
    moved = ctypes.c_int()
    hr = move_endpoint(text_range, TEXT_RANGE_END, TEXT_UNIT_CHARACTER, 1, ctypes.byref(moved))
    if hr < 0:
        return _expanded_range_rect(text_range, vtable)
    if moved.value > 0:
        rect = _range_bounds(text_range)
        if rect is not None:
            return QRect(rect.left(), rect.top(), 1, rect.height())
        if collapse(text_range, TEXT_RANGE_END, text_range, TEXT_RANGE_START) < 0:
            return None

    # 文本末尾没有后继字符。向前取一个字符，用它右侧的边界定位光标。
    moved = ctypes.c_int()
    hr = move_endpoint(text_range, TEXT_RANGE_START, TEXT_UNIT_CHARACTER, -1, ctypes.byref(moved))
    if hr < 0 or moved.value >= 0:
        return _expanded_range_rect(text_range, vtable)
    rect = _range_bounds(text_range)
    if rect is None:
        return None
    return QRect(rect.x() + rect.width(), rect.top(), 1, rect.height())


def _expanded_range_rect(text_range, vtable):
    """Compatibility path for providers that reject endpoint operations."""
    expand = ctypes.WINFUNCTYPE(
        ctypes.c_long, ctypes.c_void_p, ctypes.c_int)(vtable[6])
    expand(text_range, TEXT_UNIT_CHARACTER)
    return _range_bounds(text_range)


def _range_bounds(text_range):
    safe_array = ctypes.c_void_p()
    get_rects = ctypes.WINFUNCTYPE(
        ctypes.c_long, ctypes.c_void_p,
        ctypes.POINTER(ctypes.c_void_p))(com_vtable(text_range)[10])
    if get_rects(text_range, ctypes.byref(safe_array)) < 0 or not safe_array:
        return None
    try:
        oleaut32 = ctypes.windll.oleaut32
        lower, upper = ctypes.c_long(), ctypes.c_long()
        if oleaut32.SafeArrayGetLBound(safe_array, 1, ctypes.byref(lower)) < 0:
            return None
        if oleaut32.SafeArrayGetUBound(safe_array, 1, ctypes.byref(upper)) < 0:
            return None
        count = upper.value - lower.value + 1
        if count < 4:
            return None
        data = ctypes.c_void_p()
        if oleaut32.SafeArrayAccessData(safe_array, ctypes.byref(data)) < 0:
            return None
        try:
            values = ctypes.cast(data, ctypes.POINTER(ctypes.c_double))
            x, y, width, height = (values[i] for i in range(4))
        finally:
            oleaut32.SafeArrayUnaccessData(safe_array)
        if width < 0 or height <= 0:
            return None
        return QRect(round(x), round(y), max(1, round(width)), max(1, round(height)))
    finally:
        ctypes.windll.oleaut32.SafeArrayDestroy(safe_array)


def _current_pattern(element, pattern_id, iid):
    pattern = ctypes.c_void_p()
    get_pattern = ctypes.WINFUNCTYPE(
        ctypes.c_long, ctypes.c_void_p, ctypes.c_int,
        ctypes.POINTER(GUID), ctypes.POINTER(ctypes.c_void_p))(com_vtable(element)[14])
    if get_pattern(element, pattern_id, ctypes.byref(iid), ctypes.byref(pattern)) < 0:
        com_release(pattern)
        return None
    return pattern if pattern else None


def _selection_rect(pattern):
    ranges, text_range = ctypes.c_void_p(), ctypes.c_void_p()
    try:
        get_selection = ctypes.WINFUNCTYPE(
            ctypes.c_long, ctypes.c_void_p,
            ctypes.POINTER(ctypes.c_void_p))(com_vtable(pattern)[5])
        if get_selection(pattern, ctypes.byref(ranges)) < 0 or not ranges:
            return None

        ranges_vtable = com_vtable(ranges)
        length = ctypes.c_int()
        get_length = ctypes.WINFUNCTYPE(
            ctypes.c_long, ctypes.c_void_p,
            ctypes.POINTER(ctypes.c_int))(ranges_vtable[3])
        if get_length(ranges, ctypes.byref(length)) < 0 or length.value < 1:
            return None
        get_element = ctypes.WINFUNCTYPE(
            ctypes.c_long, ctypes.c_void_p, ctypes.c_int,
            ctypes.POINTER(ctypes.c_void_p))(ranges_vtable[4])
        if get_element(ranges, 0, ctypes.byref(text_range)) < 0 or not text_range:
            return None
        return range_rect(text_range)
    finally:
        com_release(text_range)
        com_release(ranges)


def _active_caret_rect(pattern):
    active, text_range = wintypes.BOOL(), ctypes.c_void_p()
    try:
        get_caret = ctypes.WINFUNCTYPE(
            ctypes.c_long, ctypes.c_void_p, ctypes.POINTER(wintypes.BOOL),
            ctypes.POINTER(ctypes.c_void_p))(com_vtable(pattern)[10])
        if get_caret(pattern, ctypes.byref(active), ctypes.byref(text_range)) < 0:
            return None
        if active.value and text_range:
            return range_rect(text_range)
        return None
    finally:
        com_release(text_range)


def _edit_anchor(element, focus, diag):
    control_type = ctypes.c_int()
    get_control_type = ctypes.WINFUNCTYPE(
        ctypes.c_long, ctypes.c_void_p, ctypes.POINTER(ctypes.c_int))(com_vtable(element)[21])
    if get_control_type(element, ctypes.byref(control_type)) < 0:
        diag["uia_reason"] = "cannot identify focused control"
        return None
    diag["uia_control_type"] = control_type.value
    if control_type.value != UIA_EDIT_CONTROL_TYPE_ID:
        diag["uia_reason"] = "focused control is not an edit"
        return None
    if focus is None:
        diag["uia_reason"] = "no edit bounds"
        return None
    pattern = _current_pattern(element, UIA_VALUE_PATTERN_ID, _IID_VALUE_PATTERN)
    if pattern is None:
        diag["uia_reason"] = "edit has no value pattern"
        return None
    try:
        get_readonly = ctypes.WINFUNCTYPE(
            ctypes.c_long, ctypes.c_void_p, ctypes.POINTER(wintypes.BOOL))(com_vtable(pattern)[5])
        readonly = wintypes.BOOL()
        if get_readonly(pattern, ctypes.byref(readonly)) < 0 or readonly.value:
            diag["uia_reason"] = "edit is not writable"
            return None
    finally:
        com_release(pattern)
    # 只有控件边界可用时，用文本框左侧作为近似锚点，并保留完整边界供避让。
    inset = min(focus.width() // 4, focus.height() // 2)
    return QRect(focus.left() + inset, focus.top(), 1, focus.height())


def input_rects(diag=None):
    """Find a UIA caret, or anchor to a focused writable edit with no caret geometry."""
    if diag is None:
        diag = {}
    uia_client = client()
    if not uia_client:
        diag["uia_reason"] = "no UIA client"
        return None, None
    element = ctypes.c_void_p()
    try:
        get_focused = ctypes.WINFUNCTYPE(
            ctypes.c_long, ctypes.c_void_p,
            ctypes.POINTER(ctypes.c_void_p))(com_vtable(uia_client)[8])
        if get_focused(uia_client, ctypes.byref(element)) < 0 or not element:
            diag["uia_reason"] = "no focused element"
            return None, None

        for pattern_id, iid, get_rect in (
            (UIA_TEXT_PATTERN_ID, _IID_TEXT_PATTERN, _selection_rect),
            (UIA_TEXT_PATTERN2_ID, _IID_TEXT_PATTERN2, _active_caret_rect),
        ):
            pattern = _current_pattern(element, pattern_id, iid)
            if pattern is None:
                continue
            try:
                caret = get_rect(pattern)
            finally:
                com_release(pattern)
            if caret is not None:
                diag["caret_source"] = "uia"
                return caret, _element_rect(element)

        focus = _element_rect(element)
        caret = _edit_anchor(element, focus, diag)
        if caret is not None:
            diag["caret_source"] = "uia_edit"
        return caret, focus
    except Exception:
        diag["uia_reason"] = "UIA exception"
        debuglog.exception('uia.input_rects')
        return None, None
    finally:
        com_release(element)


def candidate_rect(caret):
    """Probe UI Automation under the caret for a rendered IME candidate bar.

    Newer WeType builds render the candidate UI in TextInputHost without a
    useful top-level HWND or IMM winapi.CANDIDATEFORM.  ElementFromPoint still
    exposes the individual candidate controls and their screen bounds.
    """
    uia_client = client()
    if not uia_client or caret is None or caret.isNull() or not caret.isValid():
        return None
    try:
        client_vtable = com_vtable(uia_client)
        element_from_point = ctypes.WINFUNCTYPE(
            ctypes.c_long, ctypes.c_void_p, wintypes.POINT,
            ctypes.POINTER(ctypes.c_void_p))(client_vtable[7])
        candidates = []
        own_pid = os.getpid()
        x_values = (caret.left() + 2, caret.right() + 12,
                    caret.right() + 48, caret.right() + 96,
                    caret.right() + 180, caret.right() + 300)
        y_values = (caret.bottom() + 4, caret.bottom() + 12,
                    caret.bottom() + 24, caret.bottom() + 40,
                    caret.bottom() + 60, caret.top() - 4)
        for x in x_values:
            for y in y_values:
                element = ctypes.c_void_p()
                try:
                    point = wintypes.POINT(int(x), int(y))
                    if (element_from_point(uia_client, point,
                                           ctypes.byref(element)) < 0
                            or not element):
                        continue
                    rect = _element_rect(element)
                    if rect is None or rect.contains(caret.center()):
                        continue
                    score = placement.candidate_score(rect, caret)
                    # 自身的宠物窗口和气泡可能位于采样点上，不能参与避让。
                    if score is not None and _element_process_id(element) != own_pid:
                        candidates.append((score, rect))
                finally:
                    com_release(element)
        return min(candidates, key=lambda item: item[0])[1] if candidates else None
    except Exception:
        debuglog.exception('uia.candidate_rect')
        return None


def shutdown():
    """在创建 UIA 客户端的线程释放客户端和对应的 COM 初始化。"""
    instance = getattr(_thread_state, "client", None)
    if instance:
        del _thread_state.client
        try:
            com_release(instance)
        except Exception:
            debuglog.exception("uia.shutdown release")
        finally:
            ctypes.windll.ole32.CoUninitialize()
