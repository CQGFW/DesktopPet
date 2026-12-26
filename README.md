# DesktopPet 桌面宠物

一只常驻桌面的小猫，窗口透明、置顶、可拖拽，带呼吸与头部跟随动画。

项目提供 [Rust 原生版（Windows x64）](native/README.md) 和 Python / PySide6 版。两版共用偏好设置和用户语录。下文的运行与打包命令适用于 Python 版。

![pet](cat_soft.png)

## 功能

- 透明无边框窗口，可拖到任意位置（支持多显示器）
- 惯性抛掷：快速拖拽后松手，宠物沿拖动方向飞出，在当前屏幕内碰壁回弹、撞击时压扁，受阻尼与重力逐渐减速落回底部；飞行中左键抓取、右键菜单、滚轮或输入跟随都会立即接住它
- 始终置顶（默认开启，可在右键菜单切换）
- 自动走动（默认关闭，可在右键菜单开启）：宠物在当前屏幕右下 1/4 区域内随机游走，到达目标后停留数秒再走向下一处，向左走时自动转身；拖拽或菜单打开时暂停
- 呼吸起伏与头部跟随鼠标的动画；系统开启“减少动态效果”时自动停止动画（含自动走动、惯性抛掷与输入跟随）
- 双击互动、右键菜单、滚轮缩放（仅纵向滚动生效）
- 输入跟随（默认开启，可在右键菜单关闭）：在前台文本控件输入时跟随插入光标，临时缩小；自动避开输入框和可读取的 IME 候选区域，停止输入 1 秒后恢复原位置和缩放
- 跟随时的大小可在右键菜单「输入跟随大小」中选择（20% / 25% / 30% / 40%，为绝对比例，与平时大小无关）
- 气泡对话框，按宠物当前所在屏幕定位，停留时长随文字长度
- 键盘互动：敲键时猫爪拍打小键盘，头顶短暂显示当前按键。连续输入时只显示最新一键，用拼音输入中文时显示敲下的字母。可在右键菜单关闭「键盘互动」。
- 右键打开「字符输入统计」，可查看本次运行输入最多的 5 个字符及次数。字母区分大小写，空格和长按产生的重复字符计入，用拼音时按敲入的字母计数。关闭「键盘互动」会暂停计数，重启后重新累计。
- 闲置提醒：一段时间没有互动（约 1.5~3 分钟随机）时，宠物自动弹出一条随机语录
- 语录按情境分池：点击和闲置提醒各用一池，再按当前时段（早/午/下午/晚/深夜）追加时段语录。右键菜单「编辑语录…」会在 `%APPDATA%\DesktopPet\quotes.json` 生成一份可编辑的副本，保存后立即生效，无需重启
- 多实例保护：重复启动时不会出现第二只猫，已有的那只会露面打招呼
- 右键菜单里的开关与缩放比例会自动保存，下次启动沿用
- 本地运行日志默认开启，右键「打开运行日志」可查看最近的启动、心跳、退出和异常记录

## 运行

```powershell
pip install -r requirements.txt
python pet_v2.py
```

实现在 `desktoppet/` 包里，`pet_v2.py` 只是启动入口。（第一版单文件 `pet.py` 已从仓库移除，可在 v1.3.3 之前的历史中找到。）

## 代码结构

| 模块 | 职责 |
| --- | --- |
| `desktoppet/config.py` | 应用级常量、素材路径 |
| `desktoppet/settings.py` | QSettings 偏好持久化 |
| `desktoppet/quotes.py` | 语录分池加载（内置 `quotes.json` + 用户覆盖文件） |
| `desktoppet/single_instance.py` | 多实例保护（QLocalServer） |
| `desktoppet/probe.py` | 输入跟随探测的诊断记录与报告 |
| `desktoppet/runlog.py` | 主实例的运行记录、异常钩子与故障堆栈 |
| `desktoppet/debuglog.py` | 可选调试日志（见下） |
| `desktoppet/winapi.py` | Win32 ctypes 声明、窗口与进程查询 |
| `desktoppet/uia.py` | UI Automation（COM）封装 |
| `desktoppet/ime.py` | IME 候选框探测与节流缓存 |
| `desktoppet/placement.py` | 输入跟随的落位几何（纯函数） |
| `desktoppet/input_follow.py` | 前台插入符 / 焦点 / 候选区采集 |
| `desktoppet/keyboard.py` | 全局键盘钩子 |
| `desktoppet/sprite.py` | 素材分层 |
| `desktoppet/fling.py` | 惯性抛掷的物理核心（释放速度采样、回弹积分，纯函数） |
| `desktoppet/autostart.py` | 开机自启动（注册表） |
| `desktoppet/animation_mixin.py` | 呼吸 / 头部跟随 / 互动动画 / 撞击形变 |
| `desktoppet/walk_mixin.py` | 自动走动状态机 |
| `desktoppet/fling_mixin.py` | 惯性抛掷与屏幕内回弹的窗口侧状态机 |
| `desktoppet/input_follow_mixin.py` | 输入光标跟随的窗口侧逻辑 |
| `desktoppet/keyboard_mixin.py` | 键盘互动（脚掌拍键）绘制与响应 |
| `desktoppet/menu_mixin.py` | 右键菜单与各开关 |
| `desktoppet/bubble.py`、`pet.py`、`app.py` | 气泡、主窗口（组装各 Mixin）、入口 |

## 测试

```powershell
pip install -r requirements-dev.txt
python -m ruff check desktoppet tests pet_v2.py
python -m pytest
```

GitHub Actions 会在每次 push / PR 时跑 lint 与测试；推送 `v*` 标签时额外用 PyInstaller 构建 exe 并自动挂到对应 Release（标签必须与 `APP_VERSION` 一致）。

## 排查问题

### 桌宠意外消失

从 1.8.0 起，右键「打开运行日志」可打开 `%LOCALAPPDATA%\DesktopPet\logs`。桌宠退出后也可以把这个路径粘贴到资源管理器地址栏。日志只保存在本机，无需开启调试模式。

先看 `runtime.jsonl` 末尾。每行是一条带时区的本地时间记录，包含版本、进程号和运行秒数。文件约 1 MiB 时轮换，上一份保存在 `runtime.jsonl.1`。

| 事件 | 如何判断 |
| --- | --- |
| `start`、`heartbeat` | 主实例启动后，界面线程约每分钟记录一次心跳。重复启动时只唤醒现有桌宠。 |
| `quitting`、`exit` | 开始清理资源时记录退出来源，`menu` 表示右键退出，`qt` 表示其他 Qt 退出路径。事件循环返回后记录退出码，通常为 0。 |
| `previous_incomplete` | 新启动时发现上次缺少 `exit`，`last_time` 是上次最后一条记录的时间。休眠、卡顿和写入失败都可能造成记录间断，不能据此确定退出时刻或原因。 |
| `exception` | Python 未处理异常。查看来源、异常类型、文件名、函数和行号。回调或后台线程异常后，桌宠仍可能继续运行。 |
| `previous_fault` | 上次的故障堆栈已转存到 `fault.previous.log`，`last_write` 是该文件转存前的最后写入时间。 |

运行时，Python 的 `faulthandler` 会尝试将支持的底层故障堆栈写入 `fault.log`。只有文件非空时，下次启动才会替换旧的 `fault.previous.log`。强制结束进程或断电可能只留下最后一次心跳。日志从取得单实例锁后开始，无法追溯旧版本或更早的启动故障。

运行日志不收集按键、输入文本、局部变量或异常消息正文。底层堆栈可能包含代码文件路径，分享前请先检查。

### 输入跟随

输入跟随在某个应用或输入法上不听话时，先右键菜单 →「复制输入跟随诊断」，把剪贴板内容贴到 issue 里。报告包含探测次数与耗时、插入符来源（GUITHREADINFO / UIA）、候选框来源（微信 / IMM / UIA / 缓存）以及最近一次探测的前台进程和矩形。

程序对 Win32 / COM 的探测失败时会静默降级。需要定位时打开调试日志（输入跟随的探测路径变化时会记录一行，路径不变时每 5 秒记一次心跳）：

```powershell
$env:DESKTOPPET_DEBUG = "1"      # 输出到 stderr
$env:DESKTOPPET_LOG = "C:\pet.log"   # 或追加到文件
python pet_v2.py
```

## 打包成 exe

```powershell
pip install -r requirements-dev.txt
python -m PyInstaller DesktopPetV2.spec
```

产物在 `dist/DesktopPetV2.exe`，单文件、无控制台窗口。
版本号只在 `desktoppet/__init__.py` 的 `APP_VERSION` 里维护，`version_info.txt` 由 spec 在打包时自动生成。

