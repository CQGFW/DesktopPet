# -*- coding: utf-8 -*-
"""输入跟随的状态机：进入 / 幂等 / 各退出路径必须精确还原缩放与脚底锚点。"""
import threading
import time

import pytest
from PySide6.QtCore import QEvent, QPoint, QPointF, QRect, QTimer, Qt
from PySide6.QtGui import QFocusEvent, QMouseEvent, QWheelEvent

from desktoppet import config, input_follow, winapi

CONTEXT = input_follow.InputContext(
    QRect(300, 200, 2, 20), QRect(250, 180, 140, 45), None, QRect(0, 0, 1280, 720))


@pytest.fixture
def caret(pet, monkeypatch):
    """让 query_input_context 返回一个固定的输入上下文，并记录初始锚点。"""
    monkeypatch.setattr(input_follow, "query_input_context", lambda: CONTEXT)
    return {"scale": pet.scale,
            "foot": (pet.x() + pet.width() // 2, pet.y() + pet.height())}


def assert_following(pet, caret):
    assert pet.input_follow_active
    # 跟随大小是绝对档位，与进入前的平时大小无关
    assert abs(pet.scale - pet.input_follow_scale) < 1e-9


def assert_restored(pet, caret):
    assert not pet.input_follow_active
    assert abs(pet.scale - caret["scale"]) < 1e-9
    assert (pet.x() + pet.width() // 2, pet.y() + pet.height()) == caret["foot"]


def press(pet, dx=5):
    pet.mousePressEvent(QMouseEvent(
        QEvent.Type.MouseButtonPress, QPointF(dx, dx),
        QPointF(pet.x() + dx, pet.y() + dx), Qt.LeftButton, Qt.LeftButton,
        Qt.NoModifier))


def release(pet, dx=5):
    pet.mouseReleaseEvent(QMouseEvent(
        QEvent.Type.MouseButtonRelease, QPointF(dx, dx),
        QPointF(pet.x() + dx, pet.y() + dx), Qt.LeftButton, Qt.NoButton,
        Qt.NoModifier))


def test_idle_timeout_is_one_second():
    assert config.INPUT_IDLE_MS == 1000


def test_key_activates_and_shrinks(pet, caret):
    pet._input_on_key()
    assert_following(pet, caret)
    assert pet.input_poll_timer.isActive() and pet.input_idle_timer.isActive()


def test_poll_slows_after_typing_and_resumes_on_key(pet, caret):
    pet._input_on_key()
    assert pet.input_poll_timer.interval() == config.INPUT_POLL_MS
    pet._input_deadline -= (config.INPUT_QUIET_MS + 1) / 1000
    pet._input_follow_tick()
    assert pet.input_poll_timer.interval() == config.INPUT_SLOW_POLL_MS
    pet._input_on_key()
    assert pet.input_poll_timer.interval() == config.INPUT_POLL_MS
    pet._stop_input_follow()
    assert not pet.input_poll_timer.isActive()
    assert_restored(pet, caret)


def test_follow_reuses_both_sizes_without_accumulating_zoom_levels(pet, caret):
    normal = pet.pix.cacheKey()
    pet._input_on_key()
    small = pet.pix.cacheKey()
    assert small != normal
    pet._stop_input_follow()
    assert pet.pix.cacheKey() == normal
    pet._input_on_key()
    assert pet.pix.cacheKey() == small
    pet._stop_input_follow()
    for scale in (0.25, 0.76, 1.14, 1.5):
        pet._set_scale(scale)
        assert pet.pix.height() == round(config.BASE_H * scale)
    assert len(pet._scaled_layers) == 2


def test_repeated_keys_are_idempotent(pet, caret):
    """连续敲键不能把已缩小的比例再当成"原始比例"存一次。"""
    pet._input_on_key()
    active_scale = pet.scale
    pet._input_on_key()
    assert pet.input_saved_scale == caret["scale"]
    assert pet.scale == active_scale


def test_repeated_keys_do_not_requery(pet, caret, monkeypatch):
    """跟随激活后位置由轮询定时器刷新，按键不该再触发昂贵的跨进程查询。"""
    pet._input_on_key()
    calls = []
    monkeypatch.setattr(input_follow, "query_input_context",
                        lambda: (calls.append(1), CONTEXT)[1])
    for _ in range(8):
        pet._input_on_key()
    assert calls == []
    assert pet.input_idle_timer.isActive()


@pytest.mark.parametrize("cancel_session", [False, True])
def test_key_while_probe_is_pending_can_start_a_new_probe(pet, caret, monkeypatch, cancel_session):
    requests = []
    monkeypatch.setattr(pet._input_probe, "request", requests.append)
    pet._input_on_key()
    if cancel_session:
        pet._stop_input_follow()
    pet._input_on_key()
    assert len(requests) == 1

    old_context = CONTEXT if cancel_session else None
    pet._finish_input_probe(requests[0], old_context)
    assert not pet.input_follow_active and len(requests) == 2
    pet._finish_input_probe(requests[1], CONTEXT)
    assert_following(pet, caret)


@pytest.mark.parametrize("interaction", ["drag", "menu"])
def test_keys_do_not_start_a_probe_during_mouse_interaction(pet, caret, monkeypatch, interaction):
    if interaction == "drag":
        press(pet)
    else:
        monkeypatch.setattr(pet.menu, "isVisible", lambda: True)
    calls = []
    monkeypatch.setattr(input_follow, "query_input_context", lambda: calls.append(True))

    pet._on_global_key(ord("A"), 30, "a")

    assert not calls
    assert_restored(pet, caret)


def test_mixed_dpi_converts_relative_to_the_native_monitor_origin(monkeypatch):
    class Screen:
        def __init__(self, geometry, available, ratio):
            self.geometry = lambda: geometry
            self.availableGeometry = lambda: available
            self.devicePixelRatio = lambda: ratio

    primary = QRect(0, 0, 1920, 1080)
    secondary = QRect(-1920, -120, 1280, 720)
    work_area = QRect(-1920, -120, 1280, 680)
    screens = [Screen(primary, primary, 1.0), Screen(secondary, work_area, 1.5)]
    monkeypatch.setattr(input_follow.QApplication, "screens", lambda: screens)
    monkeypatch.setattr(winapi, "foreground_window", lambda: 7)
    native = input_follow.NativeInputContext(
        QRect(-120, 180, 1, 30), QRect(-270, 150, 210, 60),
        QRect(-150, 225, 300, 60), secondary.topLeft(), 7)

    assert input_follow.to_qt_context(native) == input_follow.InputContext(
        QRect(-720, 80, 1, 20), QRect(-820, 60, 140, 40),
        QRect(-740, 110, 200, 40), work_area)
    assert input_follow.to_qt_context(native._replace(foreground=8)) is None
    assert input_follow.to_qt_context(native._replace(origin=QPoint(100, 0))) is None


def wait_for_gui(qapp, condition):
    deadline = time.monotonic() + 1
    while time.monotonic() < deadline:
        qapp.processEvents()
        if condition():
            return
        time.sleep(0.002)
    pytest.fail("Qt did not deliver the probe result")


def test_slow_probe_keeps_gui_responsive_and_drag_cancels_its_result(async_pet, qapp, monkeypatch):
    started = threading.Event()
    release = threading.Event()
    probe_threads = []
    cleanup_threads = []
    gui_ticks = []
    geometry = async_pet.geometry()
    origin = qapp.primaryScreen().geometry().topLeft()
    context = input_follow.NativeInputContext(CONTEXT.caret, None, None, origin, 7)

    def slow_probe():
        probe_threads.append(threading.get_ident())
        started.set()
        release.wait(timeout=2)
        return context

    monkeypatch.setattr(input_follow, "query_input_context", slow_probe)
    monkeypatch.setattr(winapi, "foreground_window", lambda: 7)
    monkeypatch.setattr(input_follow.uia, "shutdown", lambda: cleanup_threads.append(
        threading.get_ident()))
    try:
        async_pet._input_on_key()
        assert started.wait(timeout=1)
        QTimer.singleShot(0, lambda: gui_ticks.append(threading.get_ident()))
        for _ in range(10):
            async_pet._input_on_key()
        qapp.processEvents()
        assert len(probe_threads) == 1 and probe_threads != gui_ticks
        assert gui_ticks == [threading.get_ident()]
        press(async_pet)
        assert async_pet.dragging
    finally:
        release.set()
    wait_for_gui(qapp, lambda: not async_pet._input_probe_pending)

    assert len(probe_threads) == 1
    assert not async_pet.input_follow_active
    assert async_pet.geometry() == geometry
    async_pet._close_input_probe()
    assert cleanup_threads == probe_threads


def test_worker_result_is_applied_on_gui_thread(async_pet, qapp, monkeypatch):
    origin = qapp.primaryScreen().geometry().topLeft()
    context = input_follow.NativeInputContext(CONTEXT.caret, None, None, origin, 7)
    consumer_threads = []
    source = input_follow.to_qt_context

    def consume(native):
        consumer_threads.append(threading.get_ident())
        return source(native)

    monkeypatch.setattr(winapi, "foreground_window", lambda: 7)
    monkeypatch.setattr(input_follow, "query_input_context", lambda: context)
    monkeypatch.setattr(input_follow, "to_qt_context", consume)
    async_pet._input_on_key()
    wait_for_gui(qapp, lambda: async_pet.input_follow_active)

    assert consumer_threads == [threading.get_ident()]
    assert async_pet.scale == async_pet.input_follow_scale


def test_keyboard_toggle_does_not_block_input_follow(pet, caret):
    """键盘互动与输入跟随是彼此独立的功能。"""
    pet.act_kb.setChecked(False)
    pet._input_on_key()
    assert_following(pet, caret)


def test_reduced_motion_suppresses_input_follow(pet, caret):
    """跟随会让宠物在屏幕上大幅跳动，属于最显眼的动效，应服从系统设置。"""
    pet.reduced_motion = True
    pet._input_on_key()
    assert not pet.input_follow_active


def test_reduced_motion_turning_on_mid_follow_restores(pet, caret, monkeypatch):
    from desktoppet import winapi
    pet._input_on_key()
    assert_following(pet, caret)
    monkeypatch.setattr(winapi, "query_reduced_motion", lambda: True)
    pet._poll_reduced_motion()
    assert_restored(pet, caret)


def test_menu_toggle_suppresses_input_follow(pet, caret):
    pet.act_input.setChecked(False)
    pet._input_on_key()
    assert not pet.input_follow_active


def test_disabling_toggle_mid_follow_restores(pet, caret):
    pet._input_on_key()
    assert_following(pet, caret)
    pet.act_input.setChecked(False)
    assert_restored(pet, caret)


def test_missing_caret_never_activates(pet, caret, monkeypatch):
    monkeypatch.setattr(input_follow, "query_input_context", lambda: None)
    pet._input_on_key()
    assert_restored(pet, caret)


@pytest.mark.parametrize("exit_path", ["stop", "click", "press", "wheel", "focus_out"])
def test_every_exit_path_restores_scale_and_foot(pet, caret, exit_path):
    """每个用户交互退出路径都必须还原缩放和脚底锚点。"""
    pet._input_on_key()
    assert_following(pet, caret)

    if exit_path == "stop":
        pet._stop_input_follow()
    elif exit_path == "click":
        press(pet)
        release(pet)
    elif exit_path == "press":
        press(pet)
    elif exit_path == "wheel":
        pet.wheelEvent(QWheelEvent(
            QPointF(10, 10), QPointF(10, 10), QPoint(0, 0), QPoint(0, 0),
            Qt.NoButton, Qt.NoModifier, Qt.NoScrollPhase, False))
    elif exit_path == "focus_out":
        pet.focusOutEvent(QFocusEvent(QEvent.Type.FocusOut))

    assert_restored(pet, caret)


class TestFollowScale:
    """跟随大小是可选的绝对档位，而不是相对平时大小的倍率。"""

    def test_default_choice_is_one_of_the_choices(self):
        assert config.INPUT_SCALE_DEFAULT in config.INPUT_SCALE_CHOICES

    def test_defaults_to_the_configured_choice(self, pet):
        assert pet.input_follow_scale == config.INPUT_SCALE_DEFAULT

    @pytest.mark.parametrize("choice", config.INPUT_SCALE_CHOICES)
    def test_follow_scale_equals_the_selected_choice(self, pet, caret, choice):
        pet._set_input_follow_scale(choice)
        pet._input_on_key()
        assert pet.input_follow_active
        assert abs(pet.scale - choice) < 1e-9

    @pytest.mark.parametrize("normal", [config.MIN_SCALE, 1.0, config.MAX_SCALE])
    def test_follow_scale_is_absolute_not_relative(self, pet, caret, normal):
        """平时大小无论调到多大多小，跟随时都是所选档位那么大。

        改动前是 平时大小 x 0.2，平时调到 25% 时跟随只剩 5%（约 13px），几乎不可见。"""
        pet._set_scale(normal)
        pet._set_input_follow_scale(0.30)
        pet._input_on_key()
        assert abs(pet.scale - 0.30) < 1e-9

    def test_exit_still_restores_the_normal_scale(self, pet, caret):
        """换档位不能影响还原目标——还原的始终是进入前的平时大小。"""
        pet._set_scale(0.75)
        foot = (pet.x() + pet.width() // 2, pet.y() + pet.height())
        pet._set_input_follow_scale(0.40)
        pet._input_on_key()
        assert abs(pet.scale - 0.40) < 1e-9
        pet._stop_input_follow()
        assert abs(pet.scale - 0.75) < 1e-9
        assert (pet.x() + pet.width() // 2, pet.y() + pet.height()) == foot
