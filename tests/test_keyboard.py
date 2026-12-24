# -*- coding: utf-8 -*-
"""键盘互动：左右分区选脚、自动重复忽略、按住 / 抬起、开关联动留白、钩子退出。"""
import time
from unittest.mock import Mock

from PySide6.QtTest import QSignalSpy

from desktoppet import keyboard

LEFT_A, RIGHT_L = ord('A'), ord('L')
ENTER = 0x0D
SPACE = 0x20


class TestSideSplit:
    def test_left_hand_key_uses_the_left_paw(self, pet):
        pet._on_global_key(LEFT_A, 30, "a")
        assert pet._held[30] == 0 and pet._paw_held[0] == 1

    def test_right_hand_key_uses_the_right_paw(self, pet):
        pet._on_global_key(RIGHT_L, 38, "l")
        assert pet._held[38] == 1

    def test_unmapped_keys_alternate_paws(self, pet):
        sides = []
        for _ in range(2):
            pet._on_global_key(SPACE, 57, "空格")
            sides.append(pet._held[57])
            pet._on_global_key_up(SPACE, 57)
        assert sides[0] != sides[1]


class TestHoldAndLift:
    def test_auto_repeat_does_not_double_count(self, pet):
        pet._on_global_key(LEFT_A, 30, "a")
        pet._on_global_key(LEFT_A, 30, "a")      # 系统自动重复
        assert pet._paw_held[0] == 1

    def test_paw_stays_down_while_held(self, pet):
        pet._on_global_key(LEFT_A, 30, "a")
        assert pet._paw_progress(0, time.monotonic()) == 1.0

    def test_paw_lifts_back_after_release(self, pet):
        pet._on_global_key(LEFT_A, 30, "a")
        pet._on_global_key_up(LEFT_A, 30)
        assert pet._paw_held == [0, 0]
        assert pet._paw_progress(0, time.monotonic() + 1.0) == 0.0

    def test_unpaired_release_is_ignored(self, pet):
        """启动前就按住的键，松开时没有配对的按下记录。"""
        pet._on_global_key_up(ord('Q'), 16)
        assert pet._paw_held == [0, 0]

    def test_same_vk_on_two_physical_keys_both_count(self, pet):
        """主键盘与小键盘 Enter 共享 vkCode，靠 scanCode + 扩展位区分。"""
        pet._on_global_key(ENTER, 28, "↵")
        pet._on_global_key(ENTER, 28 | (1 << 16), "↵")
        assert pet._paw_held[1] == 2
        pet._on_global_key_up(ENTER, 28)
        pet._on_global_key_up(ENTER, 28 | (1 << 16))
        assert pet._paw_held == [0, 0]


def test_reduced_motion_suppresses_taps(pet):
    pet.reduced_motion = True
    pet._on_global_key(ord('B'), 48, "b", "b")
    assert pet._paw_held == [0, 0]
    assert not pet._key_label
    assert pet._char_counts["b"] == 1


def test_stat_text_comes_from_layout_not_key_caption():
    user32 = Mock()
    pressed = set()
    user32.GetAsyncKeyState.side_effect = lambda vk: 0x8000 if vk in pressed else 0
    user32.GetKeyState.return_value = 0

    def translate(vk, scan, state, buf, size, flags, layout):
        buf.value = "a"
        return 1

    user32.ToUnicodeEx.side_effect = translate
    assert keyboard._key_text(user32, LEFT_A, 30, False) == ("a", "a")
    pressed.add(0x11)  # Ctrl+A
    assert keyboard._key_text(user32, LEFT_A, 30, False) == ("a", "")
    assert keyboard._key_text(user32, SPACE, 57, False) == ("空格", "")
    pressed.clear()
    assert keyboard._key_text(user32, SPACE, 57, False) == ("空格", " ")
    assert keyboard._key_text(user32, ENTER, 28, False) == ("↵", "")


def test_latest_key_replaces_previous_then_expires(pet):
    pet.key_listener.pressed.emit(LEFT_A, 30, "A", "A")
    pet.key_listener.pressed.emit(ord("1"), 2, "!", "!")
    pet.key_listener.pressed.emit(LEFT_A, 30, "A", "A")  # 按住 A 后的自动重复
    assert pet._key_label == "!"
    assert QSignalSpy(pet._key_label_timer.timeout).wait(1500)
    assert pet._key_label == ""


def test_key_label_drawn_above_cat_at_smallest_follow_scale(pet):
    pet._set_scale(0.20)
    pet.facing = -1
    pet.key_listener.pressed.emit(ENTER, 28, "↵", "")
    region = pet.rect()
    region.setHeight(pet._cat_rect().top())
    with_label = pet.grab(region).toImage()
    pet._clear_key_label()
    assert pet.grab(region).toImage() != with_label


class TestToggle:
    def test_defaults_on_with_reserved_keyboard_area(self, pet):
        assert pet.kb_enabled and pet.act_kb.isChecked()
        assert pet.bottom_pad > 0

    def test_disabling_clears_state_and_padding_keeping_the_foot(self, pet):
        foot = (pet.x() + pet.width() // 2, pet.y() + pet.height())
        pet._on_global_key(LEFT_A, 30, "a")
        pet.act_kb.setChecked(False)
        assert not pet._key_label and not pet._key_label_timer.isActive()
        assert not pet.key_listener.labels_enabled
        assert pet.bottom_pad == 0
        assert not pet._held and pet._paw_held == [0, 0]
        assert (pet.x() + pet.width() // 2, pet.y() + pet.height()) == foot

    def test_no_response_while_disabled(self, pet):
        pet.act_kb.setChecked(False)
        pet._on_global_key(ord('C'), 46, "c")
        assert pet._paw_held == [0, 0]

    def test_reenabling_restores_the_keyboard_area(self, pet):
        pet.act_kb.setChecked(False)
        pet.act_kb.setChecked(True)
        assert pet.bottom_pad > 0


class TestListenerLifecycle:
    def test_stop_ends_the_hook_thread(self, pet):
        pet.key_listener.stop()
        assert not pet.key_listener._thread.is_alive()

    def test_failure_disables_the_menu_entry(self, pet):
        """钩子装不上时菜单不能仍显示"已开启"却毫无反应。"""
        pet._on_kb_hook_failed()
        assert not pet.act_kb.isChecked()
        assert not pet.act_kb.isEnabled()
        assert "不可用" in pet.act_kb.text()


def test_left_and_right_key_sets_do_not_overlap():
    assert not (keyboard.LEFT_VKS & keyboard.RIGHT_VKS)
