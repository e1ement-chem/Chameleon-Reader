<div align="center">
  <img src="docs/assets/logo.png" width="84" alt="变色龙阅读器图标">
  <h1>变色龙阅读器</h1>
  <p><strong>框选一段文字，原地读你的书。</strong></p>
  <p>简体中文 · <a href="README.en.md">English</a></p>
  <p><a href="https://e1ement-chem.github.io/Chameleon-Reader/">官网演示</a> · <a href="https://github.com/e1ement-chem/Chameleon-Reader/releases/download/v1.0.1/Chameleon-Reader-1.0.1-Windows-x64-Setup.exe">下载安装版</a> · <a href="https://github.com/e1ement-chem/Chameleon-Reader/releases/download/v1.0.1/Chameleon-1.0-Windows-x64.zip">下载便携版</a> · <a href="https://github.com/e1ement-chem/Chameleon-Reader/releases/latest">全部下载</a></p>
</div>

## 亮点

### 在 GitHub README 里读小说

框选本页下方的「功能」和「开始阅读」，把九行文字换成《夜航》。看看每行开头的粗体、列表圆点和底部的蓝色下划线。

<p align="center"><a href="https://e1ement-chem.github.io/Chameleon-Reader/?demo=readme#features"><picture><source media="(prefers-reduced-motion: reduce)" srcset="docs/assets/readme.webp"><img src="docs/assets/readme.gif" width="740" alt="GitHub README 中两级文字、四条列表和链接原位换成小说片段"></picture></a></p>

### 让 Word 周报变成一页故事

一份周报里有两种字体、五档字号。换文后，绿色小标题、宋体正文和蓝色下划线各在原位，选区外的页眉保持不变。

<p align="center"><a href="https://e1ement-chem.github.io/Chameleon-Reader/?demo=document#features"><picture><source media="(prefers-reduced-motion: reduce)" srcset="docs/assets/document.webp"><img src="docs/assets/document.gif" width="740" alt="Word 周报换成小说《沿着海岸线回家》，保留分级标题、字体和颜色"></picture></a></p>

### 自由模仿，跟着样本换字体

先框选蓝色粗体标题，再框选宋体正文。阅读窗里的同一段小说会跟着切换字形、颜色和换行位置。

<p align="center"><a href="https://e1ement-chem.github.io/Chameleon-Reader/?demo=free#features"><picture><source media="(prefers-reduced-motion: reduce)" srcset="docs/assets/free.webp"><img src="docs/assets/free.gif" width="740" alt="自由阅读窗先后采样网页的蓝色粗体标题和宋体正文，同一段小说重新折行"></picture></a></p>

演示使用 1.0.1 引擎的实际输出。前两例按行填入示例小说，光标、框选动作和时长为演示编排。

## 功能

- **本地书架**　导入 TXT、EPUB，点选正文决定起读位置，自动记住进度。
- **书源搜索**　内置 [So Novel](https://github.com/freeok/so-novel)，支持搜索、试读和下载。
- **排版微调**　逐行调整，用格式刷统一样式，保留指定区域的原图。
- **场景记忆**　保存常用选区，恢复后接着读。页面移动时尝试自动跟随。

## 开始阅读

打开书架，选一本书或试读内置的《西游记》。选择变色龙模式后，在目标窗口按 `Ctrl + Alt + S` 框住正文。识别完成后，在选区内滚动即可翻页。

[使用指南](https://e1ement-chem.github.io/Chameleon-Reader/#guide) · [常见问题](https://e1ement-chem.github.io/Chameleon-Reader/#faq) · [更新记录](CHANGELOG.md) · [问题反馈](https://github.com/e1ement-chem/Chameleon-Reader/issues)

<a id="从源码构建"></a>

## 开发与许可

[从源码构建](rust/README.md#构建) · [完整离线源码](https://github.com/e1ement-chem/Chameleon-Reader/releases/download/v1.0.1/Chameleon-1.0-source.zip) · [第三方声明](THIRD_PARTY.md)

项目自有代码使用 [GPL-3.0-only](LICENSE)。感谢 [So Novel](https://github.com/freeok/so-novel)，其组件与适配器使用 [AGPL-3.0](rust/SoNovel/LICENSE)。

## Star 趋势

<a href="https://www.star-history.com/?repos=e1ement-chem%2FChameleon-Reader&amp;type=date&amp;legend=bottom-right">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=e1ement-chem/Chameleon-Reader&amp;type=date&amp;theme=dark&amp;legend=bottom-right">
    <img alt="变色龙阅读器 GitHub Star 趋势" src="https://api.star-history.com/chart?repos=e1ement-chem/Chameleon-Reader&amp;type=date&amp;legend=bottom-right">
  </picture>
</a>
