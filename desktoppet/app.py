# -*- coding: utf-8 -*-
"""程序入口：组装 QApplication 与宠物窗口，并在退出时释放后台资源。"""
import os
import sys

from PySide6.QtCore import QTimer
from PySide6.QtWidgets import QApplication

from . import runlog, single_instance
from .pet import Pet


def main(argv=None, instance_name=None):
    # 复用已存在的实例：一个进程里只能有一个 QApplication，
    # 这样冒烟测试可以先建好 app 再调 main()。
    app = QApplication.instance() or QApplication(
        sys.argv if argv is None else argv)
    app.setQuitOnLastWindowClosed(True)
    guard = single_instance.acquire(instance_name)
    if guard is None:
        # 已有实例在跑，已通知它露面；本进程直接退出。
        # 打包 exe 里解释器收尾时销毁 QApplication 可能卡住（见 single_instance），
        # 而此时没有任何需要落盘的状态，直接结束进程最稳妥。
        if getattr(sys, "frozen", False):
            os._exit(0)
        return 0
    log = runlog.RunLog()
    with log.monitor():
        pet = Pet()
        guard.setParent(pet)
        guard.activated.connect(pet.wake_up)
        heartbeat = QTimer(pet)
        heartbeat.timeout.connect(log.heartbeat)

        def quitting():
            heartbeat.stop()
            log.record("quitting", source="menu" if pet.menu_exit_requested else "qt")

        app.aboutToQuit.connect(quitting)
        app.aboutToQuit.connect(pet.key_listener.stop)
        app.aboutToQuit.connect(pet.save_settings)
        app.aboutToQuit.connect(pet._close_input_probe)
        try:
            pet.show()
            heartbeat.start(runlog.HEARTBEAT_MS)
            code = app.exec()
            log.record("exit", code=code)
            return code
        finally:
            heartbeat.stop()
            app.aboutToQuit.disconnect(quitting)
