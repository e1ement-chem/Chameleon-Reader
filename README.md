<div align="center">
  <img src="docs/assets/logo.png" width="84" alt="变色龙阅读器图标">
  <h1>变色龙阅读器</h1>
  <p>追求极致隐藏的变色龙摸鱼阅读器</p>
  <p><strong>框选一段文字，原地读小说。</strong></p>
  <p>简体中文 · <a href="README.en.md">English</a></p>
  <p><a href="https://e1ement-chem.github.io/Chameleon-Reader/">官网演示</a> · <a href="https://github.com/e1ement-chem/Chameleon-Reader/releases/download/v1.0.1/Chameleon-Reader-1.0.1-Windows-x64-Setup.exe">下载安装版</a> · <a href="https://github.com/e1ement-chem/Chameleon-Reader/releases/download/v1.0.1/Chameleon-1.0-Windows-x64.zip">下载便携版</a> · <a href="https://github.com/e1ement-chem/Chameleon-Reader/releases/latest">全部下载</a></p>
</div>

## 亮点

### 原位变色修改替换

随意截图框选区域，自动识别字体、间距、样式等，原地替换文字。

<p align="center"><a href="https://e1ement-chem.github.io/Chameleon-Reader/?demo=readme#features"><picture><source media="(prefers-reduced-motion: reduce)" srcset="docs/assets/readme.webp"><img src="docs/assets/readme.gif" width="740" alt="网页中多行不同样式的文字原位换成小说"></picture></a></p>

<p align="center"><a href="https://e1ement-chem.github.io/Chameleon-Reader/?demo=document#features"><picture><source media="(prefers-reduced-motion: reduce)" srcset="docs/assets/document.webp"><img src="docs/assets/document.gif" width="740" alt="文档中按原有标题、正文和下划线样式换文"></picture></a></p>

### 自由模仿，跟着样本换字体

先框选蓝色粗体标题，再框选宋体正文。阅读窗里的同一段小说会跟着切换字形、颜色和换行位置。

<p align="center"><a href="https://e1ement-chem.github.io/Chameleon-Reader/?demo=free#features"><picture><source media="(prefers-reduced-motion: reduce)" srcset="docs/assets/free.webp"><img src="docs/assets/free.gif" width="740" alt="自由阅读窗先后采样网页的蓝色粗体标题和宋体正文，同一段小说重新折行"></picture></a></p>

## 功能一览

| 功能分类 | 功能 |
| --- | --- |
| **原位变色** | 框选即读[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-select-text "在书架选好书，按 Ctrl + Alt + S 框住一段正文。松手识别后就在原位阅读，原文件不变。") · 智能吸附[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-snap "滚轮切换候选范围，按住 Ctrl 暂停吸附。拖选时按住 Shift 再松开鼠标，可微调边界。") · 本地文字识别 · 识别进度与取消<br>字体与颜色匹配 · 粗体与下划线 · 中英文混排[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-mixed-type "同一行里的中文和英文可以使用不同字体，连续文字仍按一行排版。") · 字距与行距还原 · 编号与图标保留[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-keep-icons "自动识别列表编号和图标。遇到复杂图形，可在工作台框出需要保留的原图区域。") |
| **自动跟随** | 跟随窗口移动[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-follow-window "移动原窗口时，阅读区跟着走。切到其他窗口会暂时隐藏，切回后从原进度继续。") · 跟随页面滚动[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-follow-scroll "原页面上下或左右滚动时，阅读区会尝试跟随原文。大幅缩放或重新排版后可能需要重新框选。") · 边缘自动裁切[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-edge-clip "原文只滚出一部分时，阅读区只显示还在页面内的部分。")<br>切走隐藏，切回续读 · 遮挡后重新定位 · 手动重吸附[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-reattach "在工作台点「重吸附」，查找之前的选区。找到后直接续读，无需重新拖框。") |
| **场景记忆** | 保存与重命名 · 绑定应用窗口 · 原图与换文预览<br>一键恢复场景[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-restore-scene "没有阅读框时，回到原应用按 Ctrl + Alt + R，恢复该应用最近的场景。") · 按场景自动恢复[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-auto-restore "绑定窗口并选够三行，开启窗口跟随和该场景的自动恢复。最小化主窗口后，切回布局匹配的应用即可续读。") · 移除预览与窗口标题 |
| **工作台** | 框选后先调整 · 原图、重绘与覆盖对比 · 匹配度排序[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-match-score "按原文重绘的匹配度排序，优先检查不够像的行。分数衡量字形还原效果，不代表识别正确率。") · 重绘差异标红 · 逐行与分段管理<br>全选与多选 · 手动分区与排序[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-regions "为表格或多栏文字分别画框，拖动分区调整阅读顺序，再按 Enter 重新识别。") · 指定区域保留原图 · 识别纠错与重新匹配 |
| **框内编辑** | 滚轮调字数[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-line-length "进入框内调整后，在某行上滚动改变字数。点数字可恢复自动排版。") · 拖动位置与行宽 · 拉伸或缩短片段 · 局部加粗与下划线 · 独立分段<br>局部显示原文[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-keep-text "可只保留选中的字或图标，让后面的文字继续留在原位。") · 行内样式统一 · 批量格式刷[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-format-brush "在工作台点来源行的刷子，再点目标行。也可以先多选几行，一次应用。") · 撤销与还原 |
| **自由模仿** | 拖动与缩放 · 窗口置顶 · 跨窗口字体采样[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-sampling "框选一两行样式相同的文字，把字体、粗细和颜色带到自由窗。重新采样不改变阅读进度。") · 采样匹配度[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-sample-score "手动调字后，分数变灰，表示它是上次采样的结果。") · 字体、字号与字重<br>字距、行距与边距 · 左、中、右对齐 · 自动取色与字色偏移[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-color-sampling "自动采集窗口下方的背景色。文字不够清楚时，调高字色偏移来增强对比。") · 不透明度调节[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-opacity "在半圆图标上滚动或拖动滑块，可在 20% 到 100% 之间调节自由窗的不透明度。") |
| **翻页与工具栏** | 整页翻动 · 逐行滚动[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-line-scroll "原位阅读时，同一行的不同字段一起上移，首行的格式循环到新出现的末行。") · 单行阅读[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-one-line "只在选区最上方可读的一行显示小说。") · 保留段落换行 · 框内滚轮翻书[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-wheel "默认在阅读框里滚动翻书，在框外滚动原页面。关闭滚轮翻页后，框内也可以滚动原页面。")<br>滚轮方向与灵敏度 · 章节切换与进度跳转 · 工具栏自动收起[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-toolbar "鼠标静止约两秒后收起。移到阅读区顶部约 10% 的位置，或右键点击正文即可唤回。") · 固定工具栏 |
| **本地书架** | TXT、MD、TEXT 与 EPUB[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-formats "支持未加密的文字版 EPUB。单个文件最多 128 MiB，EPUB 提取出的正文最多 32 MiB。") · 批量拖入书籍 · 粘贴正文 · 按书名、作者或格式筛选<br>选字起读[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-start-at "在书架正文中双击任意字即可从那里开始。只滚动试读不会改变已保存的进度。") · 章节目录与搜索 · 全文双向查找 · 书签定位 · 两种模式共用进度[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-shared-position "变色龙模式和自由模仿模式在本机共用同一本书的进度，切换模式可以接着读。") |
| **在线书源** | 内置 [So Novel](https://github.com/freeok/so-novel)[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-so-novel "无需另装服务。在线搜索、试读和下载会访问对应书源，实际可用性取决于站点。") · 书名或作者搜索 · 同书多版本对照 · 最新章、章数与大小<br>连续试读 · 整书下载与自动入架 · 后台下载与取消 · 下载进度与速度 · 自选下载目录 |
| **缺章处理** | 合并前核对缺章 · 跨版本补章[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-repair "在缺章旁查找其他版本，按章名或序号找到对应章节。预览并确认后才会填入正文。") · 预览与更换补入内容<br>缺章留空合并[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-merge "找不到合适的内容时，保留原章名和顺序，缺失的正文留空。") · 保留原章名与顺序 · 重启后继续核对[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-review-later "待合并清单和已补入的章节会保存在本机，重启后可从书源页继续处理。") |
| **字体库** | 系统与内置字体 · 按字体或应用名搜索 · 中文与编程字体筛选 · 字体预览与相近替代<br>导入本地字体[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-import-font "支持 TTF、OTF、TTC 和 OTC，导入后供变色龙使用，无需安装到系统。") · 扩大匹配范围[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-font-search "常用字体匹配不理想时，可尝试更多字体，识别会花更长时间。") · 字形记忆与清除[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-glyph-cache "记住识别过的字形特征，帮助下次匹配相似样式。记录不包含截图或正文，可手动清除。") · 重建字体索引 · 应用字体到选段 |
| **窗口与隐私** | 老板键[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-boss-key "按 Alt + Z 隐藏所有窗口，再按恢复。程序保留在后台，阅读进度不变。") · 双击 Ctrl 隐藏或恢复 · 移开鼠标隐藏[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-hover-hide "默认关闭。启用后，移出阅读区隐藏正文，移回后继续显示，工具栏也算阅读区。") · 移入显示延迟 · 截图与录屏排除[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-capture-protection "仅对兼容的系统和采集工具生效。屏幕共享前请隐藏阅读窗，并在接收端确认画面。")<br>本机截图自检[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-capture-test "用本机测试色块检查排除效果，不能代表所有会议或录屏软件的结果。") · 任务栏与托盘图标开关 · 关闭时收进托盘或退出 · 快捷键唤回主页[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-recall "默认按 Ctrl + O 回主页。若与其他应用的打开文件操作冲突，可修改或停用该快捷键。") |
| **偏好与诊断** | 系统、浅色与深色主题 · 设置自动保存 · 快捷键自定义与停用<br>快捷键冲突提示 · 恢复默认快捷键 · 导出诊断包[?](https://e1ement-chem.github.io/Chameleon-Reader/#feature-diagnostics "在工作台按 Ctrl + Shift + D 导出诊断包。可能包含原图和识别文字，分享前请检查。") |

[官网功能一览](https://e1ement-chem.github.io/Chameleon-Reader/#guide) · [常见问题](https://e1ement-chem.github.io/Chameleon-Reader/#faq) · [更新记录](CHANGELOG.md) · [问题反馈](https://github.com/e1ement-chem/Chameleon-Reader/issues)

<a id="从源码构建"></a>

## 开发与许可

[从源码构建](rust/README.md#构建) · [完整离线源码](https://github.com/e1ement-chem/Chameleon-Reader/releases/download/v1.0.1/Chameleon-1.0-source.zip) · [第三方声明](THIRD_PARTY.md)

项目自有代码使用 [GPL-3.0-only](LICENSE)。感谢 [So Novel](https://github.com/freeok/so-novel)，其组件与适配器使用 [AGPL-3.0](rust/SoNovel/LICENSE)。

## 其他支持

本项目认可并支持 [LINUX DO](https://linux.do/) 社区。

感谢 LINUX DO 为开发者提供了一个分享技术知识和开源作品的平台。

## Star 趋势

<a href="https://www.star-history.com/?repos=e1ement-chem%2FChameleon-Reader&amp;type=date&amp;legend=bottom-right">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=e1ement-chem/Chameleon-Reader&amp;type=date&amp;theme=dark&amp;legend=bottom-right">
    <img alt="变色龙阅读器 GitHub Star 趋势" src="https://api.star-history.com/chart?repos=e1ement-chem/Chameleon-Reader&amp;type=date&amp;legend=bottom-right">
  </picture>
</a>
