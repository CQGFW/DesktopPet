# -*- coding: utf-8 -*-
"""入口冒烟：使用独立实例名与临时日志目录，不唤醒真实桌宠。"""
import json
import uuid

import pytest
from PySide6.QtCore import QTimer

from desktoppet import app as appmod, runlog


@pytest.mark.parametrize("source", ["menu", "qt"])
def test_main_starts_and_quits_cleanly(qapp, tmp_path, monkeypatch, source):
    monkeypatch.setattr(runlog, "directory", lambda: tmp_path)
    monkeypatch.setattr(runlog, "HEARTBEAT_MS", 5)
    pet = appmod.Pet(persist=False)
    monkeypatch.setattr(appmod, "Pet", lambda: pet)
    quit_action = pet.menu.actions()[-1]
    QTimer.singleShot(100, quit_action.trigger if source == "menu" else qapp.quit)
    assert appmod.main([], instance_name=f"DesktopPet-test-{uuid.uuid4().hex}") == 0
    rows = [json.loads(line) for line in (tmp_path / "runtime.jsonl").read_bytes().splitlines()]
    assert rows[0]["event"] == "start"
    assert any(row["event"] == "heartbeat" for row in rows)
    assert rows[-2]["event"] == "quitting" and rows[-2]["source"] == source
    assert rows[-1]["event"] == "exit" and rows[-1]["code"] == 0


def test_duplicate_does_not_touch_log(qapp, monkeypatch, tmp_path):
    monkeypatch.setattr(runlog, "directory", lambda: tmp_path)
    monkeypatch.setattr(appmod.single_instance, "acquire", lambda name: None)
    assert appmod.main([]) == 0
    assert not list(tmp_path.iterdir())
