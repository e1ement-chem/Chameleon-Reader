# 中英混排与长段落

在仓库根目录用 PowerShell 执行。正常复测需要 Python 3.11 或以上、Pillow、NumPy、Rust、当前 Windows 字体及项目运行时。使用固定图片时可完全离线。报告位于 `rust/reports/paragraph-qa/index.html`，所有展示图均嵌在同一文件中。

## 复测

```powershell
.\.venv\Scripts\python.exe -X utf8 rust\tools\paragraph_qa.py --jobs 2 --out rust\reports\paragraph-qa\current
.\.venv\Scripts\python.exe -X utf8 rust\tools\paragraph_report.py --final rust\reports\paragraph-qa\current --output rust\reports\paragraph-qa\current.html
```

复测需使用空输出目录，避免覆盖已有结果。`--example` 可指定预先构建的 `paragraph_qa.exe`。如果只希望从保存的实际 PNG 复核统计，可运行下列命令。

```powershell
.\.venv\Scripts\python.exe -X utf8 rust\tools\paragraph_qa.py --score-only --out rust\reports\paragraph-qa\first
.\.venv\Scripts\python.exe -X utf8 rust\tools\paragraph_qa.py --score-only --out rust\reports\paragraph-qa\final
.\.venv\Scripts\python.exe -X utf8 rust\tools\paragraph_report.py
```

可选的 `rust/tests/paragraph-qa/render.py` 用 Playwright 和本地无头 Edge 在内存中复绘全部 24 张图片，验证字节与页面布局。已冻结的测试集禁止重新写入。浏览器升级、字体变动可能使复绘校验失败。

## 测试设计

- `paragraphs.txt` 含 60 对自写文案。每行用竖线分隔原文和换文，花括号和方括号标出两种行内文字样式。去掉标记后，每对的 Unicode 字符个数相等，全组原文共 2,770 字符。包括长句、文档、次要信息与深色技术说明。各档 DPI 使用不同句子，不能据此单独估计 DPI 的因果影响。
- 每张截图有五行。先用独立 HTML 渲染原图和目标图，冻结 `cases.json` 与各图 SHA-256 校验和。首轮结果保存在 `first/`。修复原文数字标点和跨字族空格后，同一批输入上的结果保存在 `final/`，属于回归复测。
- 每张图启动独立 Rust 进程和临时目录，仅在目录中放一张原图。先做默认 OCR、字体拟合、审阅和重绘，写完 `analysis.json` 和 `proof.png` 后通知 Python。再由标准输入发送换文。原文答案、目标参考图与 HTML/CSS 均留在评分端。程序还会验证接收文案后原分析结果及重绘文件未改变。
- `auto` 按检测顺序给每行固定文字，使用换文字符个数为上限，保留默认审阅决定。`source_limits` 在收到任何换文前，从单独复制的识别结果调用按原文字数设置上限的接口，随后以保留段落的方式读入整份 TXT，不设置逐行固定文字。该项仅在复测存在。
- `flow` 和 `paragraphs` 分别是默认连续阅读、仅保留段落两种设置。它们按原有物理宽度自然分页，可能把部分正文排到下一行或下一页。`match` 和 `forced` 用于对照原样匹配以及强制启用所有行的效果。
- 分数按既定行高纵向分区，覆盖完整图片。RGB 任一通道不同即计一处差异，分母是两图非背景像素的并集。另计实际落入每行的文案是否与目标完全一致、需要改变的像素中有多少改对，以及对固定换文结果单独进行的 OCR 回读。严格匹配包含标点和空白，另列忽略空白的回读结果。
- 数据不包括现场应用的内容变化或桌面窗口遮挡。纯色背景、已安装字体和等字符数的样本不能保证任意页面同样达标。
