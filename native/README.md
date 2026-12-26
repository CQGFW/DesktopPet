# DesktopPet Rust 原生版

Windows x64 桌宠。程序以 Win32 分层窗口显示猫咪，Direct2D 负责绘制，DirectWrite 负责文字。猫图和初始语录在编译时嵌入 EXE。运行时无需安装 Python、Qt 或 Rust。

## 试用和切换

按下方[构建与验证](#构建与验证)步骤编译后，可在 `native\target\release\` 中找到 `desktop-pet.exe`。

- 需要和原版并排查看时，从项目根目录运行 `& .\native\target\release\desktop-pet.exe --preview`。预览使用默认设置和独立的单实例锁，关闭跨应用键盘输入、偏好写入、用户语录编辑、运行日志及自启动设置。右键「退出」即可关闭预览。
- 正常使用时，先退出原版，再双击 Rust 版。常规启动和原版共用单实例互斥体。旧版仍在运行时，启动新版会尝试唤醒旧版并退出。
- 正式模式读取并保存原有偏好，包括置顶、走动、键盘互动、输入跟随、常规缩放和跟随大小。窗口从主屏底部开始显示。右键菜单中的「开机自动启动」共用原有启动项，只有手动切换才会写入。若需更换已启用的启动路径，在目标版本中取消勾选后再勾选。
- 如需回退，退出 Rust 版，启动保留的 Python 版或按[项目说明](../README.md#运行)从源码运行。两版共用用户语录和偏好，无需转换数据。

## 功能对照

| 模块 | 行为 |
|---|---|
| main、motion | 透明置顶、鼠标转头、呼吸、点击语录和三种动画、滚轮缩放、拖拽、抛掷回弹、自动走动、左右镜像、系统减少动态效果 |
| draw | 猫图分层和羽化、脚底锚定、撞击变形、小键盘与拍爪、短暂键名、圆角气泡。猫图高度不超过 260 像素时复用呼吸帧，缓存预算为 2800 KiB，换尺寸或方向时失效 |
| keys | Windows Raw Input 接收物理按键，键盘互动使用当前键名和本次运行的字符计数。菜单显示最高五项。关闭互动后暂停计数，重启清空 |
| probe、motion | 工作线程通过 Win32 和 UI Automation 获取插入符几何位置，以窗口、IMM 和 UI Automation 探测输入法候选条。按键后跟随，停键 1 秒恢复，支持 20%、25%、30%、40% 四档 |
| shell、storage | 多显示器和 DPI、右键菜单、单实例唤醒、开机启动、原有注册表偏好、语录覆盖、日志和诊断 |

闲置约 90 至 180 秒后随机弹出语录。右键「编辑语录」创建或打开 `%APPDATA%\DesktopPet\quotes.json`，保存后下一次取词生效。用户配置中的有效语录池按名称覆盖内置内容。

正式模式下开启键盘互动会短暂显示其他应用中按下的键，录屏或输入敏感信息时可在菜单关闭。字符计数只驻留内存。输入跟随开关独立，两项都关闭时注销键盘输入。

右键「打开运行日志」查看 `%LOCALAPPDATA%\DesktopPet\logs`。日志记录启动、心跳、退出和异常，Rust panic 堆栈记录到 fault.log。调试开关沿用 DESKTOPPET_DEBUG 和 DESKTOPPET_LOG。诊断可能包含前台程序名称及矩形，分享前请检查。

## 构建与验证

请先安装 MSVC x64 Build Tools、Windows SDK 和 rustup。在项目根目录打开 PowerShell。切入 native 后 Cargo 会读取项目内的工具链选择和静态运行库配置。

```powershell
Set-Location .\native
$cargo = Join-Path $HOME '.cargo\bin\cargo.exe'
& $cargo fmt --all -- --check
& $cargo clippy --locked --release --all-targets -- -D warnings
& $cargo test --locked --release
& $cargo build --locked --release
& .\target\release\desktop-pet.exe --preview
```

构建产物为 `native\target\release\desktop-pet.exe`。请保留项目根目录的 `cat_soft.png` 和 `quotes.json` 以便重新编译。

呼吸帧共用相同的键盘底部像素，完全不透明的连续像素只保存颜色值。在上述 PowerShell 会话中运行 `& $cargo test --release --locked isolated_window_state_machine -- --nocapture` 可以核对默认尺寸两个朝向的 17 帧缓存大小，并检查每一帧还原后是否与直接绘制逐像素一致。

使用 `--smoke` 时先关闭预览实例，并将工作目录设在新建空目录。测试会短暂显示独立窗口，使用模拟按键，将自身绘图缓冲区导出为 idle.png、key.png 和 bubble.png，然后退出。它不截取桌面。

## 实机验收

同机比较时，保持屏幕 DPI、桌宠大小和动效设置一致。记录预览模式和正式模式的区别，先预热，再按秒采样至少 30 秒。CPU 用进程 CPU 时间增量除以墙钟时长和逻辑处理器数量。工作集和专用工作集分别报告。还应在目标机器核对不同输入法的候选窗口、跨不同 DPI 屏幕拖动、休眠恢复、开机启动和长期内存变化。
