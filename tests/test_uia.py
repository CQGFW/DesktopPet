# -*- coding: utf-8 -*-
"""UI Automation 层的降级契约。

这两条路径在开发机上很难真正跑通（需要真实的前台插入符与 IME 候选条），
但它们必须在拿不到 UIA 客户端时"安静地返回空值"而不是抛异常——
一旦抛出，异常会被 query_input_context 的兜底吞掉，表现为输入跟随整个失灵。"""
import ctypes
import uuid
from ctypes.wintypes import BOOL, RECT
from unittest.mock import Mock

import pytest
from PySide6.QtCore import QRect

from desktoppet import uia


def test_input_rects_degrades_to_a_none_pair(monkeypatch):
    monkeypatch.setattr(uia, "client", lambda: None)
    assert uia.input_rects() == (None, None)


def test_candidate_rect_degrades_to_none(monkeypatch):
    monkeypatch.setattr(uia, "client", lambda: None)
    assert uia.candidate_rect(QRect(10, 10, 2, 20)) is None


def test_candidate_rect_rejects_an_invalid_caret(monkeypatch):
    monkeypatch.setattr(uia, "client", lambda: object())
    assert uia.candidate_rect(None) is None
    assert uia.candidate_rect(QRect()) is None


def test_element_bounds_are_a_native_rect_with_edge_coordinates(monkeypatch):
    @ctypes.WINFUNCTYPE(ctypes.c_long, ctypes.c_void_p, ctypes.POINTER(RECT))
    def get_bounds(_element, bounds):
        bounds[0] = RECT(-900, 150, -650, 190)
        return 0

    monkeypatch.setattr(uia, "com_vtable", lambda element: {
        43: ctypes.cast(get_bounds, ctypes.c_void_p).value,
    })
    assert uia._element_rect(123) == QRect(-900, 150, 250, 40)


@pytest.mark.parametrize(("moves", "bounds", "expected_x", "collapse_count"), [
    ([(1, 1, 1)], [QRect(30, 40, 8, 16)], 30, 1),
    ([(1, 1, 0), (0, -1, -1)], [QRect(30, 40, 8, 16)], 38, 1),
    ([(1, 1, 1), (0, -1, -1)], [None, QRect(30, 40, 8, 16)], 38, 2),
    ([(1, 1, 0), (0, -1, 0)], [None], None, 1),
])
def test_text_range_uses_character_edges_at_start_and_end(
    monkeypatch, moves, bounds, expected_x, collapse_count
):
    pointer = ctypes.c_void_p
    move_calls, collapse_calls = [], []
    remaining_moves = iter(moves)
    remaining_bounds = iter(bounds)

    @ctypes.WINFUNCTYPE(ctypes.c_long, pointer, ctypes.c_int, pointer, ctypes.c_int)
    def collapse(_range, endpoint, _other_range, other_endpoint):
        collapse_calls.append((endpoint, other_endpoint))
        return 0

    @ctypes.WINFUNCTYPE(
        ctypes.c_long, pointer, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.POINTER(ctypes.c_int)
    )
    def move(_range, endpoint, unit, count, moved):
        move_calls.append((endpoint, unit, count))
        requested = next(remaining_moves, None)
        moved[0] = requested[2] if requested is not None else 0
        return 0

    @ctypes.WINFUNCTYPE(ctypes.c_long, pointer, ctypes.c_int)
    def expand(_range, _unit):
        return 0

    methods = {6: expand, 14: move, 15: collapse}
    monkeypatch.setattr(uia, "com_vtable", lambda _obj: {
        slot: ctypes.cast(method, pointer).value for slot, method in methods.items()
    })
    monkeypatch.setattr(uia, "_range_bounds", lambda _obj: next(remaining_bounds))

    expected = None if expected_x is None else QRect(expected_x, 40, 1, 16)
    assert uia.range_rect(pointer(1)) == expected
    assert move_calls == [(endpoint, 0, count) for endpoint, count, _ in moves]
    assert collapse_calls == [(1, 0)] * collapse_count


def _mock_focused_element(monkeypatch, methods, bounds):
    pointer = ctypes.c_void_p
    pointer_out = ctypes.POINTER(pointer)

    @ctypes.WINFUNCTYPE(ctypes.c_long, pointer, pointer_out)
    def get_focused(_client, result):
        result[0] = 2
        return 0

    tables = {1: {8: get_focused}, **methods}
    monkeypatch.setattr(uia, "client", lambda: pointer(1))
    monkeypatch.setattr(uia, "com_vtable", lambda obj: {
        slot: ctypes.cast(method, pointer).value for slot, method in tables[obj.value].items()
    })
    monkeypatch.setattr(uia, "_element_rect", lambda _element: bounds)
    monkeypatch.setattr(uia, "com_release", lambda _obj: None)


def test_input_rects_requests_the_sdk_text_pattern_interface(monkeypatch):
    pointer = ctypes.c_void_p
    pointer_out = ctypes.POINTER(pointer)
    get_pointer = ctypes.WINFUNCTYPE(ctypes.c_long, pointer, pointer_out)

    @ctypes.WINFUNCTYPE(ctypes.c_long, pointer, ctypes.c_int, ctypes.POINTER(uia.GUID), pointer_out)
    def get_pattern(_element, pattern_id, iid, result):
        sdk_iid = uuid.UUID("32eba289-3583-42c9-9c59-3b6d9a1e9b6a").bytes_le
        if pattern_id != 10014 or bytes(iid.contents) != sdk_iid:
            return -2147467262  # E_NOINTERFACE
        result[0] = 3
        return 0

    @get_pointer
    def get_selection(_pattern, result):
        result[0] = 4
        return 0

    @ctypes.WINFUNCTYPE(ctypes.c_long, pointer, ctypes.POINTER(ctypes.c_int))
    def get_length(_selection, result):
        result[0] = 1
        return 0

    @ctypes.WINFUNCTYPE(ctypes.c_long, pointer, ctypes.c_int, pointer_out)
    def get_range(_selection, _index, result):
        result[0] = 5
        return 0

    caret, focus = QRect(115, 203, 1, 18), QRect(110, 200, 200, 24)
    methods = {2: {14: get_pattern}, 3: {5: get_selection}, 4: {3: get_length, 4: get_range}}
    _mock_focused_element(monkeypatch, methods, focus)
    monkeypatch.setattr(uia, "range_rect", lambda text_range: caret if text_range.value == 5 else None)

    assert uia.input_rects() == (caret, focus)


def test_text_pattern2_recovers_an_active_caret_without_selection(monkeypatch):
    pointer = ctypes.c_void_p
    pointer_out = ctypes.POINTER(pointer)

    @ctypes.WINFUNCTYPE(ctypes.c_long, pointer, ctypes.c_int, ctypes.POINTER(uia.GUID), pointer_out)
    def get_pattern(_element, pattern_id, iid, result):
        sdk_iid = uuid.UUID("506a921a-fcc9-409f-b23b-37eb74106872").bytes_le
        if pattern_id == 10024 and bytes(iid.contents) == sdk_iid:
            result[0] = 3
        return 0

    @ctypes.WINFUNCTYPE(ctypes.c_long, pointer, ctypes.POINTER(BOOL), pointer_out)
    def get_caret(_pattern, active, result):
        active[0] = 1
        result[0] = 4
        return 0

    caret, focus = QRect(115, 203, 1, 18), QRect(110, 200, 200, 24)
    _mock_focused_element(monkeypatch, {2: {14: get_pattern}, 3: {10: get_caret}}, focus)
    monkeypatch.setattr(uia, "range_rect", lambda text_range: caret if text_range.value == 4 else None)
    diag = {}

    assert uia.input_rects(diag) == (caret, focus)
    assert diag["caret_source"] == "uia"


@pytest.mark.parametrize(("control_type", "readonly", "reason"), [
    (50004, False, None),
    (50004, True, "edit is not writable"),
    (50008, False, "focused control is not an edit"),
])
def test_only_writable_focused_edits_get_an_approximate_anchor(
    monkeypatch, control_type, readonly, reason
):
    pointer = ctypes.c_void_p
    pointer_out = ctypes.POINTER(pointer)

    @ctypes.WINFUNCTYPE(ctypes.c_long, pointer, ctypes.c_int, ctypes.POINTER(uia.GUID), pointer_out)
    def get_pattern(_element, pattern_id, iid, result):
        sdk_iid = uuid.UUID("a94cd8b1-0844-4cd6-9d2d-640537ab39e9").bytes_le
        if pattern_id == 10002 and bytes(iid.contents) == sdk_iid:
            result[0] = 3
        return 0

    @ctypes.WINFUNCTYPE(ctypes.c_long, pointer, ctypes.POINTER(ctypes.c_int))
    def get_control_type(_element, result):
        result[0] = control_type
        return 0

    @ctypes.WINFUNCTYPE(ctypes.c_long, pointer, ctypes.POINTER(BOOL))
    def get_readonly(_pattern, result):
        result[0] = readonly
        return 0

    focus = QRect(-900, 100, 240, 24)
    methods = {2: {14: get_pattern, 21: get_control_type}, 3: {5: get_readonly}}
    _mock_focused_element(monkeypatch, methods, focus)
    diag = {}
    anchor, actual_focus = uia.input_rects(diag)

    assert actual_focus == focus and diag["uia_control_type"] == control_type
    if reason is None:
        assert anchor == QRect(-888, 100, 1, 24)
        assert diag["caret_source"] == "uia_edit"
    else:
        assert anchor is None and "caret_source" not in diag
        assert diag["uia_reason"] == reason


def test_repeated_creation_failures_balance_every_com_initialization(monkeypatch):
    ole32 = Mock()
    ole32.CoInitializeEx.side_effect = [0, 1, 1, uia.RPC_E_CHANGED_MODE]
    ole32.CoCreateInstance.return_value = -1
    monkeypatch.setattr(uia.ctypes.windll, "ole32", ole32)
    for _ in range(4):
        assert uia.client() is None
    uia.shutdown()
    assert ole32.CoCreateInstance.call_count == 3
    assert ole32.CoUninitialize.call_count == 3


def test_success_caches_client_and_shutdown_is_idempotent(monkeypatch):
    def create(*args):
        args[-1]._obj.value = 123
        return 0

    ole32 = Mock()
    ole32.CoInitializeEx.return_value = 0
    ole32.CoCreateInstance.side_effect = create
    release = Mock()
    monkeypatch.setattr(uia.ctypes.windll, "ole32", ole32)
    monkeypatch.setattr(uia, "com_release", release)

    instance = uia.client()
    assert instance.value == 123 and uia.client() is instance
    uia.shutdown()
    uia.shutdown()
    release.assert_called_once_with(instance)
    ole32.CoInitializeEx.assert_called_once_with(None, uia.COINIT_MULTITHREADED)
    ole32.CoUninitialize.assert_called_once_with()
