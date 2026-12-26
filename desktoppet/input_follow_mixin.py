# -*- coding: utf-8 -*-
"""输入跟随 Mixin：前台输入时临时缩小并跟随光标，避开输入框与 IME 候选区。

停止输入 1 秒后恢复原位置与缩放。服从系统"减少动态效果"开关。"""
import time

from PySide6.QtCore import QPoint, QTimer, Qt

from . import config, input_follow, placement


class InputFollowMixin:
    """输入跟随的状态机：进入 → 轮询刷新位置 → 空闲超时退出并还原。

    依赖宿主提供：self.scale、self.input_follow_enabled、self.input_follow_scale、
    self.reduced_motion、self._set_scale()、self._apply_geometry()、
    self._stop_fling()、self.update()、self.size()、self.move()、self.x()、
    self.y()、self.width()、self.height()。"""

    def _init_input_follow(self):
        # 输入跟随：保存进入前的缩放 / 脚底位置，短周期刷新跨进程光标。
        self.input_follow_active = False
        self.input_saved_scale = None
        self.input_saved_foot = None
        self._input_session = 0
        self._input_probe_pending = False
        self._input_retry_requested = False
        self._input_deadline = 0.0
        self._input_probe = input_follow.InputProbe(self)
        self._input_probe.completed.connect(self._finish_input_probe, Qt.QueuedConnection)
        self.input_idle_timer = QTimer(self)
        self.input_idle_timer.setSingleShot(True)
        self.input_idle_timer.setTimerType(Qt.PreciseTimer)
        self.input_idle_timer.timeout.connect(self._stop_input_follow)
        self.input_poll_timer = QTimer(self)
        self.input_poll_timer.setInterval(config.INPUT_POLL_MS)
        self.input_poll_timer.timeout.connect(self._input_follow_tick)

    def _move_to_input_context(self, context):
        pos = placement.safe_position(context.caret, context.focus,
                                      context.candidate, self.size(),
                                      context.screen)
        if self.pos() != pos:
            self.move(pos)

    def _set_input_follow(self, on):
        """开关输入跟随；关闭时立刻退出跟随并还原位置与缩放。"""
        self.input_follow_enabled = on
        if not on:
            self._stop_input_follow()
        self._schedule_save()

    def _set_input_follow_scale(self, value):
        """选择跟随大小档位。

        不重新缩放当前跟随：contextMenuEvent 弹菜单前必定先 _stop_input_follow()，
        用户不可能在跟随进行中改档位，下次输入时自然生效。"""
        self.input_follow_scale = value
        for choice, action in self.follow_scale_actions.items():
            action.setChecked(choice == value)
        self._schedule_save()

    def _input_follow_allowed(self):
        return (self.input_follow_enabled and not self.reduced_motion
                and not self.dragging and not self.menu.isVisible())

    def _input_on_key(self):
        """Enter or refresh input-follow mode when the foreground exposes a caret."""
        if not self._input_follow_allowed():
            return
        self._input_deadline = time.monotonic() + config.INPUT_IDLE_MS / 1000
        self.input_idle_timer.start(config.INPUT_IDLE_MS)
        # 连续按键不能反复重启轮询，否则可能一直等不到下一次探测。
        if self.input_poll_timer.interval() != config.INPUT_POLL_MS:
            self.input_poll_timer.setInterval(config.INPUT_POLL_MS)
        if not self.input_follow_active:
            if self._input_probe_pending:
                self._input_retry_requested = True
            else:
                self._request_input_context()

    def _request_input_context(self):
        if self._input_probe_pending:
            return
        self._input_probe_pending = True
        self._input_probe.request(self._input_session)

    def _finish_input_probe(self, session, native_context):
        self._input_probe_pending = False
        retry_requested = self._input_retry_requested
        self._input_retry_requested = False
        if not self._input_follow_allowed() or time.monotonic() >= self._input_deadline:
            return
        if session != self._input_session:
            # 旧请求执行期间又有新按键时，给新会话补一次探测。
            self._request_input_context()
            return
        context = input_follow.to_qt_context(native_context)
        if context is None:
            if retry_requested:
                self._request_input_context()
            return
        if not self.input_follow_active:
            self._stop_fling()   # 飞行中被输入接住：先停在当前位置，再记锚点
            self.input_saved_scale = self.scale
            self.input_saved_foot = QPoint(
                self.x() + self.width() // 2, self.y() + self.height())
            self.input_follow_active = True
            self._set_scale(self.input_follow_scale)
            self.input_poll_timer.start()
        self._move_to_input_context(context)

    def _input_follow_tick(self):
        """Refresh after the target application has processed the latest key."""
        if self.input_follow_active and self._input_follow_allowed():
            remaining = (self._input_deadline - time.monotonic()) * 1000
            if remaining <= 0:
                return
            # 停键后短暂维持高频，等待候选框更新；余下时间降低跨进程探测频率。
            if (remaining <= config.INPUT_IDLE_MS - config.INPUT_QUIET_MS
                    and self.input_poll_timer.interval() != config.INPUT_SLOW_POLL_MS):
                self.input_poll_timer.setInterval(config.INPUT_SLOW_POLL_MS)
            self._request_input_context()

    def _stop_input_follow(self):
        """Leave input mode and restore the exact pre-input scale and foot anchor."""
        self.input_idle_timer.stop()
        self.input_poll_timer.stop()
        self._input_deadline = 0.0
        self._input_retry_requested = False
        self._input_session += 1
        if not self.input_follow_active:
            return
        saved_scale = self.input_saved_scale
        saved_foot = QPoint(self.input_saved_foot)
        self.input_follow_active = False
        self.input_saved_scale = None
        self.input_saved_foot = None
        self._set_scale(saved_scale)
        self._apply_geometry(saved_foot.x(), saved_foot.y())
        self.update()

    def _close_input_probe(self):
        self._stop_input_follow()
        self._input_probe.close()
