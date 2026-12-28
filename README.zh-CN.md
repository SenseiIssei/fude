<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/banner-dark.svg">
    <img src="docs/readme/banner-light.svg" alt="fude，为数位板打造的绘画软件" width="100%">
  </picture>
</p>

<p align="center"><a href="README.md">English</a> | 简体中文</p>

<p align="center"><b>给数位板用的绘画软件：一点就开，跟得上你的笔，也不占你的内存。</b></p>

<p align="center">
  <a href="https://github.com/SenseiIssei/fude/releases/latest"><img src="docs/readme/download.svg" alt="下载 Windows 版 fude" width="340"></a>
</p>

<p align="center">
  <a href="https://github.com/SenseiIssei/fude/releases/latest"><img src="https://img.shields.io/github/v/release/SenseiIssei/fude?style=flat-square&color=e5533f&label=release" alt="最新版本"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/SenseiIssei/fude?style=flat-square&color=2b4a78" alt="MIT 许可证"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-24344f?style=flat-square" alt="Windows 10 和 11">
  <a href="https://github.com/SenseiIssei/fude/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/SenseiIssei/fude/ci.yml?style=flat-square&label=tests" alt="测试"></a>
</p>

<p align="center">
  <img src="docs/stroke.gif" alt="在 fude 里一笔一笔画出富士山、太阳和大海" width="100%">
  <br><sub><i>fude（筆）在日语里是“毛笔”的意思。这幅画由 fude 自带的演示模式画成：它把带笔压的笔画重新送进平时用的那套笔刷引擎。</i></sub>
</p>

## 为什么做 fude

我想要一个灵感一来就能马上打开的绘画软件。Krita 和 Clip Studio 都很好，但体积大，在旧一点的笔记本上感觉很明显。fude 在你落笔之前就已经启动好了；你停下来想的时候，它也跟着停下来。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/compare-dark.svg">
  <img src="docs/readme/compare-light.svg" alt="fude 与 Krita 5.3.5 对比：窗口出现 30 毫秒对 4.6 秒，内存 103 MB 对 505 MB，磁盘占用 15 MB 对 575 MB" width="100%">
</picture>

<details>
<summary>全部测量数据和测量方法</summary>

Windows 11，RTX 4080，fude 0.3.1 正式版，对比 Krita 5.3.5：

| | fude | Krita |
|---|---|---|
| 启动后主窗口出现 | **30 毫秒**（冷启动约 0.1 秒） | 4.6 秒（冷启动 13.9 秒） |
| 空画布时的内存（专用字节） | **103 MB** | 505 MB |
| 空闲时的 CPU | **0 %** | 0.2 到 0.8 % |
| 线程数 | 21 | 61 到 76 |
| 磁盘占用 | **15 MB**，单个文件 | 575 MB |

在 NVIDIA 显卡上 fude 使用 Vulkan，因为这样驱动占用的内存更少。其他显卡一律使用 DirectX 12，同一台电脑改用它时是 167 MB。刚下载的 exe 第一次启动大约需要 135 MB，因为显卡驱动这时要准备着色器，而且这部分内存要等 fude 关闭才会释放。之后每次启动都回到 103 MB。Windows 的专用字节也包含放在显卡上的图层，所以画面越大数字越大：打开一个 2400 x 1500、17 个图层的 PSD 时，fude 占用 420 MB。

每个笔的采样点都直接进入当前帧：从输入事件到画面完成，在简单的 2400 x 1500 画布上需要 1.1 毫秒，在上面那个 PSD 里需要 1.4 毫秒（中位数，95 % 的情况分别低于 2.1 毫秒和 2.3 毫秒）。fude 最多只排队一帧（mailbox 呈现模式）。画面没有变化时，fude 会休眠，完全不占 CPU。

</details>

## 功能

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/features-dark.svg">
  <img src="docs/readme/features-light.svg" alt="笔压和倾斜、数位板、图层和蒙版、PSD 读写、选区和变换、空闲时很安静" width="100%">
</picture>

- **笔刷**，支持笔压、倾斜和笔身旋转：铅笔、墨水笔、针管笔、硬边圆、柔边圆、喷枪、马克笔、书法笔、粉笔、水彩、鬃毛笔、干画笔、喷溅、涂抹、混色、湿混合等。大小、不透明度、流量、角度、散布、硬度和颜色都可以按自定义曲线跟随笔压、倾斜、速度、方向、距离或随机变化。还有单根毛发的笔尖、湿边、杂色、双重画笔、九种模式的纸张纹理、自定义笔尖图像，以及三种防抖方式。可以导入 Photoshop（`.abr`）和 Krita（`.kpp`、`.bundle`）的笔刷，也能把自己的笔刷存成文件分享。笔刷列表支持搜索、标签和收藏。
- **对称和辅助线**：镜像对称和最多 16 轴的放射对称，用来画无缝纹理的平铺模式，透视辅助线，以及能让笔画贴着走的直尺、椭圆和曲线。画完一笔停住不动，它就会变成规整的直线、弧线、椭圆或矩形。
- **数位板**：支持 Wintab（完整笔压范围，多为 8192 级）和 Windows Ink，可编辑笔压曲线，有给左手用户把板子转 180° 用的左手模式，笔上的按键可以设为平移、吸管、橡皮、旋转或弹出面板。在触摸屏上可以用手指移动、缩放和旋转视图。
- **图层**：图层组、Photoshop 的全部 27 种混合模式和 Krita 的四种、不透明度、锁定、剪贴蒙版和图层蒙版。图层组也可以有蒙版和样式。可以同时处理多个图层，链接、对齐、搜索、用颜色标记，并保存为图层复合。
- **调整图层**，不改动原图：色阶、曲线、色相/饱和度（含颜色范围和着色）、亮度/对比度、曝光度、自然饱和度、色彩平衡、通道混合器、可选颜色、黑白、照片滤镜、`.cube` 颜色查找、渐变映射、阈值、色调分离、反相，以及作为滤镜图层的高斯模糊、USM 锐化和高反差保留，每个都有自己的蒙版。
- **工具**：能封住线稿缺口的填充、套索填充、任意多种颜色的渐变、直线和形状、吸管、仿制图章、修复画笔、减淡、加深和海绵、不用 AI 的内容识别填充和修补、可一直编辑的文字（包括日文，可竖排、可沿路径排列）、导航器、同一张画的第二视图，以及点一下就能取色的参考图面板。
- **选区**：矩形、椭圆、自由套索、多边形套索和磁性套索、魔棒、选区画笔、快速蒙版、色彩范围，以及能处理头发和毛发的边缘细化。选区可以变换、扩展、平滑，并随图片一起保存。
- **变换和裁剪**：自由变换、透视、变形、网格、笼形和操控变形、液化、内容识别缩放，以及能拉直画面和校正透视的裁剪工具。缩放时读取像素的方式可以选择，从最近邻到 Lanczos。
- **颜色**：带配色方案和色域蒙版的色轮，HSV、HSL、OKLCH、RGB 和 CMYK 滑块，可以调颜料的混色板，从图片以及 `.gpl`、`.aco`、`.ase` 文件得到的色板，从 `.grd` 和 `.ggr` 导入的渐变。
- **像素画模式**：硬边像素、没有拐角的单像素线条和像素网格。
- **滤镜和调整**：30 多种带实时预览的滤镜：高斯、镜头、表面、旋转和缩放模糊，中间值、减少杂色、高反差保留、油画、彩色半调、云彩、旋转扭曲、置换、镜头校正等；所有调整都可直接应用，另有自动色阶、重复上次滤镜、渐隐，还有直方图面板。
- **漫画页面**：用一条线切开的分格、随文字变大的对话框、集中线和速度线、网点。形状可以合并，也可以从 SVG 置入或导出为 SVG。
- **填充图层、文件图层和形状图层**：绘制时实时计算的纯色、渐变和图案，跟随磁盘上的文件更新的图片，以及能用路径工具继续编辑的直线、形状和曲线。它们都可以一直编辑，也可以栅格化。
- **图层样式**：描边、投影、内阴影、外发光、内发光、斜面和浮雕、光泽、颜色、渐变和图案叠加，画的时候实时显示，并可存为预设。
- **对象**：把多个图层合成一个，可以无损变换，也可以当作单独的图片编辑，包括 Photoshop 的嵌入式智能对象。
- **动画**：在时间轴上逐帧绘制，或用关键帧控制位置、旋转、大小和不透明度，支持摄像机、停留帧、洋葱皮、灯箱、动画蒙版和音轨。可导出 MP4、GIF、动态 PNG、PNG 序列或精灵表，也可导入 GIF、动态 PNG 和视频。**延时回放**保存的是笔画而不是屏幕截图，再把它们重新画成一段影片。
- **每个文档可选 16 位或 32 位浮点通道**，渐变更柔和，也能表现比白色更亮的光。新建图片默认 8 位，最省内存：16 位每个图层占两倍，32 位占四倍。
- **色彩管理**：文档和文件中的 ICC 配置文件、指定和转换配置文件、按显示器自己的配置文件显示、带色域警告的软打样，以及针对打印机配置文件的 CMYK 文件。
- **文件**：自有的无损 `.fude` 格式，可读写分层 PSD（图层组、混合模式、剪贴、蒙版、调整图层、图层样式、智能对象、已保存的选区、纯色和渐变填充），可读取大型文档（`.psb`），可读写 OpenRaster（`.ora`），可读取 Krita 文件（`.kra`），可读写 PNG、JPEG、TIFF 和无损 WebP，CMYK 支持 TIFF 和 PSD。有未保存的改动时，每隔几分钟会写一份恢复副本。
- **安静的工作区**：跟随 Windows 的深色和浅色主题、可以重新排列的停靠面板、可保存的工作区、专注模式、100 到 200 % 的界面缩放，以及能搜索所有命令的命令面板（Ctrl+Shift+P）。
- **像 Photoshop 或 Krita 一样的快捷键**：每个命令（超过 400 个）都能自定义，自带一套 Photoshop 键位（默认）和一套 Krita 键位。完整列表见 [docs/SHORTCUTS.md](docs/SHORTCUTS.md)（英文）。
- **流畅的视图**：以光标为中心缩放，旋转和镜像画布，右键弹出笔刷和颜色面板。
- **撤销**：对画面、图层、选区和帧的每一步改动都能撤销，并有历史记录面板。

<p align="center">
  <img src="docs/screenshot.png" alt="深色主题的 fude，打开着富士山演示画：图层样式窗口给太阳加了发光，小船用洋葱皮做了三帧动画，下方是时间轴，右侧是颜色、笔刷和图层" width="100%">
</p>

## 安装

从 [Releases](https://github.com/SenseiIssei/fude/releases/latest) 下载 `fude.exe`，直接运行。只有一个 15 MB 的文件，不用安装，支持 Windows 10 和 11。

也可以用 Rust 自己编译：

```
cargo install --git https://github.com/SenseiIssei/fude
```

目前软件界面还没有中文。

## 数位板设置

大多数驱动（Wacom、绘王 Huion、XP-Pen、高漫 GAOMON 等）都提供 Wintab，有的话 fude 就会用它。驱动里的“Windows Ink”也请保持打开，这样两种方式都能用，fude 会选更合适的那个。细节和完整的按键列表在软件的帮助菜单里（Help，Shortcuts and tablet setup）。

## 编译

```
cargo build --release
```

发布配置使用 fat LTO、单个 codegen unit，并去除符号。`fude --selftest <folder>` 不用笔就能驱动真正的软件：它会绘画、填充、变换、保存、读取和导出，检查像素，并写出截图和报告。`cargo test` 运行单元测试。

如果显卡驱动出问题，可以用 `FUDE_BACKEND=dx12` 或 `FUDE_BACKEND=vulkan` 换另一种方式访问显卡，`FUDE_BACKEND=warp` 则使用较慢的软件渲染。

README 里的图片由 `node docs/readme/src/build.mjs <fonts>` 画成 SVG，文字存为轮廓（fontTools、Klee One 和 Zen Maru Gothic）。

## 现状

fude 接下来的方向写在 [ROADMAP.md](ROADMAP.md)，[docs/PARITY.md](docs/PARITY.md) 把它和 Photoshop、Krita 逐项做了对比（都是英文）。到目前为止，fude 只在一台装有 NVIDIA 显卡的电脑和一块数位板上使用和测试过，所以来自其他数位板和显卡的反馈非常有帮助。如果出了问题，fude 会写出 `%LOCALAPPDATA%\Fude\crash.txt`，请把它附在 [issue](https://github.com/SenseiIssei/fude/issues) 里。

已知限制：

- 目前只支持 Windows。
- exe 还没有签名，所以第一次启动前 SmartScreen 可能会询问一次。
- Krita 不读取 PSD 文件里的剪贴标记，所以 fude 的剪贴蒙版在那里会显示成普通图层。fude 是按 PSD 格式说明写入的。
- PSD 文件里的调整图层、图层样式和填充图层遵循 Photoshop 的文件格式说明，但还没有在 Photoshop 里实际检查过。Krita 5.3 显示的调整图层没有效果，而且其中一些（亮度/对比度、色相/饱和度）Photoshop 自己的算法略有不同，所以那里的颜色可能会有一点差别。
- 图案填充、带蒙版的填充、文件图层、形状图层和文字只有在 `.fude` 文件里才能继续编辑，其他格式只保存像素。PSD 里带滤镜或链接文件的智能对象会作为像素打开。OpenRaster 没有调整图层，PSD 没有滤镜图层，所以保存时会省略，fude 会提示你。
- 文档始终是 RGB：CMYK 文件打开后变成 sRGB，写出 CMYK 时是一张合并后的图。
- 视频由 Windows 自己写成 MP4（H.264）。Windows N 需要先安装媒体功能包。图层组没有关键帧，只有单个图层才有。
- 超过 8 位的文档里，蒙版、选区、文字和形状的边缘、延时回放以及导出的动画都是 8 位，只有 PNG（16 位）、PSD 和 `.fude` 文件能保留更细的颜色。Krita 5.3 打不开 32 位的 PSD。
- 使用 JPEG 或传真压缩的 TIFF、BigTIFF、Lab 和 YCbCr 颜色的文件无法打开。WebP 只能无损写出。
- 新版 fude 能打开所有旧版的 `.fude` 文件。反过来，旧版会略去它不认识的内容，或者打不开文件。

## 支持

fude 是免费的，以后也一直免费。如果它对你有用，可以在 [Ko-fi](https://ko-fi.com/senseiissei) 请我喝杯咖啡，让我晚上能继续做下去。

## 许可证

[MIT](LICENSE)
