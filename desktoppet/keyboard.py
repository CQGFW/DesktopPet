# -*- coding: utf-8 -*-
"""全局键盘监听：后台线程挂 WH_KEYBOARD_LL 低阶钩子并泵消息。"""
import ctypes
import ctypes.wintypes as wintypes
import sys
import threading

from PySide6.QtCore import QObject, Signal

from . import debuglog, winapi

WH_KEYBOARD_LL = 13
WM_KEYDOWN, WM_SYSKEYDOWN = 0x0100, 0x0104
WM_KEYUP, WM_SYSKEYUP = 0x0101, 0x0105
WM_QUIT = 0x0012
PM_NOREMOVE = 0x0000
LLKHF_EXTENDED = 0x01           # 扩展键位（如小键盘 Enter），参与物理键标识
LLKHF_INJECTED = 0x10           # 软件合成按键（SendInput 等），不触发拍击
KB_TAP_HOLD_MS = 90         # 脚掌压在键上的保持时长
KB_TAP_LIFT_MS = 130        # 抬回悬停位的过渡时长
KEY_LABEL_MS = 550

_KEY_NAMES = {
    0x08: "⌫", 0x09: "Tab", 0x0D: "↵", 0x14: "Caps", 0x1B: "Esc",
    0x20: "空格", 0x21: "PgUp", 0x22: "PgDn", 0x23: "End", 0x24: "Home",
    0x25: "←", 0x26: "↑", 0x27: "→", 0x28: "↓", 0x2D: "Ins", 0x2E: "Del",
    0x5B: "Win", 0x5C: "Win", 0xA0: "Shift", 0xA1: "Shift", 0xA2: "Ctrl",
    0xA3: "Ctrl", 0xA4: "Alt", 0xA5: "Alt",
}


def _key_text(user32, vk, scan, extended):
    """返回键帽文字和可计数的输入字符，同一次布局转换供两者使用。"""
    if vk in _KEY_NAMES:
        if vk != 0x20:
            return _KEY_NAMES[vk], ""
        return _KEY_NAMES[vk], "" if _shortcut_down(user32) else " "
    if 0x70 <= vk <= 0x87:
        return f"F{vk - 0x70 + 1}", ""
    thread = user32.GetWindowThreadProcessId(user32.GetForegroundWindow(), None)
    layout = user32.GetKeyboardLayout(thread)
    state = (ctypes.c_ubyte * 256)()
    state[0x10] = 0x80 if user32.GetAsyncKeyState(0x10) & 0x8000 else 0  # Shift
    state[0x14] = user32.GetKeyState(0x14) & 1  # Caps Lock
    if user32.GetAsyncKeyState(0xA5) & 0x8000:  # AltGr 布局以 Ctrl + 右 Alt 选字
        state[0x11] = state[0x12] = state[0xA5] = 0x80
    buf = ctypes.create_unicode_buffer(64)
    # 标志 4 保留前台程序的死键状态，显示按键不能干扰实际输入。
    count = user32.ToUnicodeEx(vk, scan, state, buf, len(buf), 4, layout)
    label = buf[:abs(count)]
    if label and label.isprintable():
        return label, label if count > 0 and not _shortcut_down(user32) else ""
    count = user32.GetKeyNameTextW((scan << 16) | (int(extended) << 24), buf, len(buf))
    return buf[:count], ""


def _shortcut_down(user32):
    down = user32.GetAsyncKeyState
    if down(0x5B) & 0x8000 or down(0x5C) & 0x8000:  # Win
        return True
    # AltGr 会同时按下 Ctrl 与右 Alt，布局仍可输出可打印字符。
    ctrl = bool(down(0x11) & 0x8000)
    right_alt = bool(down(0xA5) & 0x8000)
    return bool(down(0xA4) & 0x8000) or ctrl != right_alt


# 左手区按键：ESC/Tab/Caps/左Shift/左Ctrl/Win/Alt、1~6、QWERT、ASDFG、ZXCVB
LEFT_VKS = frozenset(
    [0x1B, 0x09, 0x14, 0xA0, 0xA2, 0x5B, 0xA4]
    + list(range(0x31, 0x37))
    + [ord(c) for c in "QWERTASDFGZXCVB"])
RIGHT_VKS = frozenset(
    [0x08, 0x0D, 0xA1, 0xA3, 0xBA, 0xBB, 0xBC, 0xBD, 0xBE, 0xBF, 0xDB, 0xDC, 0xDD, 0xDE]
    + [0x30, 0x37, 0x38, 0x39]
    + [ord(c) for c in "YUIOPHJKLNM"])


class KBDLLHOOKSTRUCT(ctypes.Structure):
    _fields_ = [("vkCode", wintypes.DWORD),
                ("scanCode", wintypes.DWORD),
                ("flags", wintypes.DWORD),
                ("time", wintypes.DWORD),
                ("dwExtraInfo", wintypes.WPARAM)]   # ULONG_PTR


class KeyListener(QObject):
    """全局键盘监听：后台线程挂 WH_KEYBOARD_LL 低阶钩子 + 消息循环。
    物理按键按下 / 松开时发 pressed(vk, key_id, label, text) / released(vk, key_id) 信号
    （跨线程队列投递到主线程）；key_id 由 scanCode + 扩展位组成，用于区分
    共享同一 vkCode 的物理键（如主键盘 / 小键盘 Enter）。注入的合成按键忽略。
    仅监听不拦截（总是 CallNextHookEx 放行）。钩子安装失败发 failed 信号。
    先连好信号再调 start()；stop() 阻塞等待线程解钩退出。"""
    pressed = Signal(int, int, str, str)
    released = Signal(int, int)
    failed = Signal()

    def __init__(self, labels_enabled=True):
        super().__init__()
        self.labels_enabled = labels_enabled
        self._tid = None
        self._started = threading.Event()   # 消息队列就绪或安装失败后置位
        self._thread = threading.Thread(target=self._run, daemon=True)

    def start(self):
        self._thread.start()

    def _fail(self, reason):
        """报告"钩子不可用"。

        必须在钩子线程内调用：跨线程 emit 会排队到主线程事件循环，等 Pet 构造
        完成后才投递。若改成在 start() 里同步 emit，槽会在 Pet.__init__ 中途运行，
        碰到尚未初始化的属性。"""
        debuglog.log("KeyListener unavailable: %s" % reason)
        self._started.set()       # 失败也置位，stop() 不必等超时
        try:
            self.failed.emit()
        except RuntimeError:
            pass                  # 退出阶段 QObject 已销毁

    def _run(self):
        if sys.platform != "win32":
            self._fail("global keyboard hook requires Windows")
            return
        try:
            self._hook_and_pump()
        except Exception:
            debuglog.exception("KeyListener thread")
            self._fail("hook thread crashed")

    def _hook_and_pump(self):
        user32 = ctypes.windll.user32
        winapi.configure()  # 前台窗口和线程 ID 的指针宽度声明
        user32.GetKeyboardLayout.argtypes = (wintypes.DWORD,)
        user32.GetKeyboardLayout.restype = wintypes.HANDLE
        user32.ToUnicodeEx.argtypes = (
            wintypes.UINT, wintypes.UINT, ctypes.POINTER(ctypes.c_ubyte),
            wintypes.LPWSTR, ctypes.c_int, wintypes.UINT, wintypes.HANDLE)
        user32.GetKeyNameTextW.argtypes = (wintypes.LONG, wintypes.LPWSTR, ctypes.c_int)
        HOOKPROC = ctypes.WINFUNCTYPE(
            wintypes.LPARAM, ctypes.c_int, wintypes.WPARAM, wintypes.LPARAM)
        user32.SetWindowsHookExW.restype = ctypes.c_void_p
        user32.SetWindowsHookExW.argtypes = (
            ctypes.c_int, HOOKPROC, wintypes.HINSTANCE, wintypes.DWORD)
        user32.CallNextHookEx.restype = wintypes.LPARAM
        user32.CallNextHookEx.argtypes = (
            ctypes.c_void_p, ctypes.c_int, wintypes.WPARAM, wintypes.LPARAM)
        user32.UnhookWindowsHookEx.restype = wintypes.BOOL
        user32.UnhookWindowsHookEx.argtypes = (ctypes.c_void_p,)
        user32.GetMessageW.restype = ctypes.c_int
        user32.GetMessageW.argtypes = (
            ctypes.POINTER(wintypes.MSG), wintypes.HWND, wintypes.UINT, wintypes.UINT)
        user32.PeekMessageW.restype = wintypes.BOOL
        user32.PeekMessageW.argtypes = (
            ctypes.POINTER(wintypes.MSG), wintypes.HWND,
            wintypes.UINT, wintypes.UINT, wintypes.UINT)

        def proc(n_code, w_param, l_param):
            if n_code >= 0:
                kb = ctypes.cast(l_param, ctypes.POINTER(KBDLLHOOKSTRUCT))[0]
                if not (kb.flags & LLKHF_INJECTED):
                    key_id = int(kb.scanCode) | ((int(kb.flags) & LLKHF_EXTENDED) << 16)
                    try:
                        if w_param in (WM_KEYDOWN, WM_SYSKEYDOWN):
                            label = text = ""
                            if self.labels_enabled:
                                label, text = _key_text(user32, kb.vkCode, kb.scanCode,
                                                        bool(kb.flags & LLKHF_EXTENDED))
                            self.pressed.emit(int(kb.vkCode), key_id, label, text)
                        elif w_param in (WM_KEYUP, WM_SYSKEYUP):
                            self.released.emit(int(kb.vkCode), key_id)
                    except RuntimeError:
                        pass   # 退出阶段 QObject 已销毁
            return user32.CallNextHookEx(None, n_code, w_param, l_param)

        self._proc = HOOKPROC(proc)   # 持有引用，防止回调被 GC
        hook = user32.SetWindowsHookExW(WH_KEYBOARD_LL, self._proc, None, 0)
        if not hook:
            self._fail("SetWindowsHookExW returned NULL")
            return
        try:
            msg = wintypes.MSG()
            # PeekMessage 强制创建本线程消息队列，之后 stop() 的投递才可达
            user32.PeekMessageW(ctypes.byref(msg), None, WM_QUIT, WM_QUIT, PM_NOREMOVE)
            self._tid = ctypes.windll.kernel32.GetCurrentThreadId()
            self._started.set()
            while user32.GetMessageW(ctypes.byref(msg), None, 0, 0) > 0:
                pass
        finally:
            user32.UnhookWindowsHookEx(ctypes.c_void_p(hook))

    def stop(self):
        """通知钩子线程退出并等待其解钩结束（最多 1 秒）。"""
        if not self._thread.is_alive():
            return
        if self._started.wait(timeout=1.0) and self._tid:
            if not ctypes.windll.user32.PostThreadMessageW(self._tid, WM_QUIT, 0, 0):
                return    # 投递失败：不再空等，线程为 daemon 随进程退出
        self._thread.join(timeout=1.0)
