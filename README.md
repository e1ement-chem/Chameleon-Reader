<div align="center">
  <img src="rust/chameleon.png" width="88" alt="变色龙图标" />
  <h1>变色龙阅读器</h1>
  <p>Chameleon Reader · Windows x64</p>
  <p>框选一段文字，沿用它的字体和排版阅读自己的书。</p>
  <p><a href="https://github.com/e1ement-chem/Chameleon-Reader/releases/latest">下载最新版</a> · <a href="#快速上手">快速上手</a> · <a href="CHANGELOG.md">更新记录</a> · <a href="rust/README.md">开发说明</a></p>
</div>

![变色龙工作台，左边预览，右边逐行调整](rust/reports/reader-light.png)

## 下载

| 文件 | 适用场景 |
| --- | --- |
| [Windows 安装包](https://github.com/e1ement-chem/Chameleon-Reader/releases/download/v1.0.0/Chameleon-Reader-1.0.0-Windows-x64-Setup.exe) | 日常使用。安装到当前用户目录，可创建快捷方式 |
| [Windows 便携包](https://github.com/e1ement-chem/Chameleon-Reader/releases/download/v1.0.0/Chameleon-1.0-Windows-x64.zip) | 完整解压到可写目录，运行 `变色龙.exe` |
| [完整离线源码](https://github.com/e1ement-chem/Chameleon-Reader/releases/download/v1.0.0/Chameleon-1.0-source.zip) | 含运行资源、锁定的 Windows 构建依赖和许可原文 |

建议使用 Windows 10 或 11 x64。安装版和便携版均含 OCR 模型、字体与书源组件。无需单独安装 Java。如系统提示缺少运行库，请安装 [Microsoft Visual C++ x64 运行库](https://aka.ms/vs/17/release/vc_redist.x64.exe)。升级前请先从托盘退出正在运行的旧版。

## 快速上手

1. 在书架里试读《西游记》，或导入 TXT、EPUB。在正文点选起读位置。
2. 选择 **变色龙模式**，按 `Ctrl + Alt + S` 框选网页或文档中的正文。识别完成后原位阅读，原文件内容保持不变。
3. 需要调整时，点击托盘图标或还原任务栏窗口即可进入工作台。用「手动分区（更准确）」拆开不同区域，或用「选择保留原图区域」保留图片和图标。

**自由模仿模式**可直接打开浮窗。把鼠标移到正文顶部或右键唤出工具栏。选择采样后框选喜欢的字体，也可以自己调字号、间距和透明度。

![自由模仿模式](rust/reports/free-mode.png)

**页面移动后**，阅读层会尝试自动跟随。若原文错位，在工作台点击「重吸附」即可重新定位并续读。页面大幅重排、被遮挡或出现相似段落时，可能需要重新框选。应用内「关于 → 使用文档」提供完整离线手册。

## 常用按键

| 操作 | 默认按键 |
| --- | --- |
| 框选阅读 | `Ctrl + Alt + S` |
| 向下翻页或滚动 | `Ctrl + ↑` |
| 向上翻页或滚动 | `Ctrl + ↓` |
| 原位微调 | `Ctrl + Alt + D` |
| 在工作台重吸附，或恢复已保存场景 | `Ctrl + Alt + R` |
| 隐藏或恢复 | `Alt + Z` |
| 明确返回主页 | `Ctrl + O` |

在「设置 → 快捷键」可自定义或清空组合键。两组默认方向键仅在阅读期间启用。`Ctrl + O` 是全局快捷键，若与其他软件的打开文件功能冲突，可改为其他组合键。

## 书源和数据

从「书源」搜索书名或作者，选择试读或下载。章节未全部下载时，程序保留已完成的内容。可以从其他版本手动补章，也可以保留空章合并。下载目录在书源页底部更改。

本地书籍、识别和排版可离线使用。主动搜索、打开在线章节或下载时会访问对应书源。请遵守来源站的访问条件和作品许可。配置、书签和下载默认位于 `%LOCALAPPDATA%\Chameleon`。便携版也使用该目录。屏幕共享和录制工具对窗口保护的支持各异，使用前请在目标软件中确认效果。

## 从源码构建

完整源码包支持离线编译。通过 Git 克隆的工作区省略了大体积二进制资源。先从 [v1.0.0 Release](https://github.com/e1ement-chem/Chameleon-Reader/releases/tag/v1.0.0) 下载 `Chameleon-1.0-source.zip` 和同名 `.sha256`，放在一起。

在 Windows x64 上安装 Rust stable MSVC、Visual Studio C++ 生成工具、Windows SDK 和 Python 3.11+，然后从仓库根目录运行以下 PowerShell 命令。

```powershell
python -B -X utf8 .\rust\tools\restore_resources.py -Archive "$HOME\Downloads\Chameleon-1.0-source.zip"
Set-Location rust
cargo build --release --locked --bin chameleon
cargo test --release --locked
```

资源恢复脚本会核验完整归档与所需文件，不会覆盖校验失败的现有文件。发布构建、安装包生成和验收方式见[开发说明](rust/README.md)。

## 反馈和许可

遇到问题时，请在 [Issues](https://github.com/e1ement-chem/Chameleon-Reader/issues) 提供 Windows 版本、显示缩放、复现步骤和预期结果。上传截图前请移除个人信息和工作内容。

变色龙自有代码采用 [GNU GPL v3.0](LICENSE)（GPL-3.0-only）。感谢 [So Novel](https://github.com/freeok/so-novel) 项目。其组件和适配器采用 [GNU AGPL v3.0](rust/SoNovel/LICENSE)。模型、字体、字典、书籍、图标和其他素材保留各自权利，详见[第三方说明](THIRD_PARTY.md)。
