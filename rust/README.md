# 变色龙 1.0.1 · Windows x64

[离线使用文档](reports/guide.html) · [验收记录](reports/qa.html)

## 构建

在 Windows x64 安装 Rust stable MSVC、Visual Studio C++ 生成工具、Windows SDK 和 Python 3.11+。从 [1.0.1 发布页](https://github.com/e1ement-chem/Chameleon-Reader/releases/tag/v1.0.1) 下载 `Chameleon-1.0-source.zip` 和同名 `.sha256`，放在一起。

**Git 克隆的项目**省略了字体、模型及运行组件。在仓库根目录执行以下命令，用完整源码包恢复并核验本地资源。首次编译需要联网获取 Cargo 依赖。

```powershell
python -B -X utf8 .\rust\tools\restore_resources.py -Archive "$HOME\Downloads\Chameleon-1.0-source.zip"
Set-Location rust
cargo build --release --locked --bin chameleon
cargo test --release --locked
```

**完整离线源码包**已含锁定的依赖。完整解压后，在 rust 目录执行

```powershell
cargo build --release --locked --offline --bin chameleon
cargo test --release --locked --offline
cargo clippy --release --locked --offline --all-targets -- -D warnings
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\tools\package.ps1 -StageOnly
```

打包需要 Python 3.11 或更高版本。程序运行需要 Microsoft Visual C++ x64 运行库。开发版本使用默认 target 目录和同级的 runtime、assets、上一级 anytext/models69。分发时保留整个便携文件夹。解压后把「使用文档.html」与程序放在同一目录。

## 功能入口

- [主页](src/hub.rs) 和 [动画](src/mode_previews.rs) 只提供两个模式。[关于页](src/welcome.rs)提供版本、手册、上游仓库链接和赞赏码。
- [识别流程](src/app.rs) 在新框选时隐藏主窗口，[进度条](src/desktop/scan_progress.rs) 在独立线程显示，完成整次识别再交给阅读窗口。默认移开鼠标仍显示。设置中的「框选后先调整」允许先回工作台核对。
- [自由模仿模式](src/pocket.rs) 通过 [样式面板](src/pocket_style.rs) 采样，识别的物理像素按窗口 DPI 换算。保留现有自由窗设置。旧版已保存的固定区域仍按原场景打开。
- [书源搜索](src/novel_search.rs) 通过按需启动的 [So Novel 适配器](SoNovel/bridge/Bridge.java) 完成搜索、预览和下载。[任务管理](src/so_process.rs) 使用进程管道，不监听端口。搜索结果提供最新章名、章节数和大小。书源页底部可以打开或更改保存目录，默认保存到 %LOCALAPPDATA%\Chameleon\books\downloads。更改只影响之后保存的书，不移动已有文件。
- [缺章清单](src/merge_view.rs) 支持根据原题与章号查找候选，只有用户确认后才会使用替代正文。点击书源页底部的路径可打开当前目录。
- [补章与合并](src/book_merge.rs) 按 UTF-8 字节位置补入用户确认的正文，保留原章节名。部分下载成功时先保存在 %LOCALAPPDATA%\Chameleon\books\pending，允许退出后继续处理。一次只保留一份待合并任务。成功入架或明确放弃后清理。正在联网下载的任务在程序退出时会停止。
- 自由窗的下箭头收起工具栏。移入顶端 10% 或右键唤回。图钉只固定工具栏。窗口置顶在阅读样式中调整。
- 工具栏为独立的 [Win32 窗口](src/free_rail.rs)。正常情况下停靠在阅读区上方，空间不足时切到下方。显示和隐藏不会改变正文的高度或分页。
- 主窗口的关闭按钮默认收进托盘，可在设置中切换行为。阅读期间点任务栏或托盘默认回工作台，保留阅读会话和用户手动选择的页面。Ctrl + O 仍直接打开主页。正常阅读中自动跟随，只有未定位时才需手动重试。
- 自动场景只在本次运行中复用原窗口、原选区且像素未变的文档。焦点变化不会启动 OCR。页面变化后需手动恢复场景。
- [主窗口](src/native_ui.rs) 使用 winit、egui 和 CPU 绘制器。默认跟随系统主题。配置、书签和本地诊断位于 %LOCALAPPDATA%\Chameleon。请勿随源码分发个人配置、书籍或屏幕样本。

## 复验

扩展测试在独立 Windows 桌面进行，依赖 pywin32、Pillow 和 NumPy。使用文档的浏览器验证还需要 Playwright 和 Edge。测试前退出正在调试的程序并先编译示例。

```powershell
cargo build --release --locked --offline --examples
python -B tools/window_check.py target/release/chameleon.exe
python -B tools/portable_reading.py target/release/chameleon.exe --seconds 30 --hold-progress
python -B tools/quick_flow.py --native
python -B tools/quick_flow.py --runs 2
python -B tools/quick_flow.py --workbench
python -B tools/quick_flow.py --resample
python -B tools/scene_flow.py --instant
python -B tools/sonovel_check.py --images
python -B tools/sonovel_bench.py --runtime SoNovel --chapters 1500 --limit 100 --delay-ms 140 --first-delay-ms 1200 --report local_speed
python -B tools/sonovel_bench.py --runtime SoNovel --chapters 1500 --limit 100 --delay-ms 900 --first-delay-ms 3500 --no-keep-alive --report local_slow
python -B tools/guide.py --check
```

测速脚本只使用本机合成书和临时目录，统计启动子进程至收到完成事件的时间，随后逐字节校验导出文本。

使用合成输入和测试窗口。屏幕环境、字库、字体版本和应用抗锯齿方式都会影响结果。窗口保护和定位请在目标应用单独验证。

## 构建 Windows 安装包

先用 Windows PowerShell 运行 tools/package.ps1，得到完整的便携目录。安装构建机需要 NSIS 3.13 Unicode。在 rust 目录运行

    .\tools\installer.ps1 -PortableDirectory ..\dist\Chameleon-1.0 -OutputDirectory ..\dist

安装脚本支持 -MakeNSISPath 指定 makensis.exe 路径。测试生成独立用户目录，使用 tools/installer_check.ps1 的临时配置进行验收。

## 书源与致谢

感谢 [freeok/so-novel](https://github.com/freeok/so-novel) 及社区。完整包内含 [v1.12.1](https://github.com/freeok/so-novel/releases/tag/v1.12.1) 的 app.jar、书源规则、Windows Java 运行时及上游对应源码。无需单独安装 Java。见 [许可](SoNovel/LICENSE)、[声明](SoNovel/DISCLAIMER.md) 和 [组件来源](assets/Catalog-NOTICE.txt)。本版只查询支持直接 HTTPS 的站点。命令通道可闲置 45 秒，书目通道 12 秒。使用短期目录缓存，并在内存中预取下一章。

随包规则移除了上游五项分站并发预设，全部来源共用 [config.ini](SoNovel/config.ini) 的下载设置，默认 100 路。实际并发受章节数、请求间隔和响应速度影响。收到访问拒绝或限流时停止后续请求。

源码包已含 Bridge.class。需要修改适配器时，使用 JDK 21 执行 `python SoNovel/bridge/compile.py`。也可通过 `--ecj` 指定已校验的 Eclipse ECJ 3.40.0。重新编译后需要重新核对变更并更新 assets/sonovel.sha256 中对应文件的校验值。测试使用隔离目录和自制 HTML 样书。

## 分发

本软件使用 MiSans 和 HarmonyOS Sans，详见 assets/fonts/misans/LICENSE.pdf、assets/fonts/harmonyossans/LICENSE.txt 和 runtime/FontPack-NOTICE.txt。保留 fonts、models、notices 下的授权与声明。自有代码适用 GPL-3.0-only。So Novel 与适配器适用 AGPL-3.0。字体、字典、图书、图标和其他素材各自保留原有权利。