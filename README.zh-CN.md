<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="128" height="128" alt="Tether 的应用图标：珊瑚色数据线上的一部薄荷绿手机">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  在 Mac 上镜像并操控 iPhone、iPad、模拟器和 Android 模拟器，<br>
  还能把同一批设备交给你的编程智能体，你在一旁看着它干活。
</p>

<p align="center">
  <a href="README.md">English</a> · 简体中文 · <a href="README.ja.md">日本語</a>
</p>

<p align="center">
  <a href="https://github.com/ldakhoa/tether/releases/latest"><b>下载</b></a> ·
  <a href="https://khoale.space/apps/tether/">网站</a> ·
  <a href="#安装">安装</a> ·
  <a href="#功能">功能</a> ·
  <a href="README.md#screenshots">截图</a> ·
  <a href="README.md#what-works-where">各类设备支持情况</a> ·
  <a href="README.md#connecting-an-agent">连接智能体</a> ·
  <a href="README.md#building-from-source">从源码构建</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="App/Screenshots/main-light.png">
    <img src="App/Screenshots/main-dark.png" width="900" alt="Tether 的主窗口：左侧是设备列表，中间是镜像出来的 iPhone，右侧是检查器">
  </picture>
</p>

Tether 是一款 macOS 应用。它把设备的屏幕显示在 Mac 的窗口里，让你直接点按和输入，并把开发应用时常用的工具
（日志、崩溃报告、网络流量、Build & Run、无障碍检查）放在旁边的检查器中。同一批设备还通过 Model Context
Protocol（MCP）服务器开放给 Claude Code、Codex、Cursor 等 AI 编程智能体，通过 `tether` 命令开放给脚本和
CI；凡是有风险的操作，都要先经你批准。

> Tether 还很年轻。模拟器的功能最完整；真机和 Android 模拟器支持的功能少一些
> （见 [各类设备支持情况](README.md#what-works-where)）。

> 本页只翻译了简介、安装和功能列表，内容以[英文 README](README.md) 为准；应用界面目前只有英文，所以菜单和按钮
> 的名称保留原文。

## 安装

1. 从[最新发布](https://github.com/ldakhoa/tether/releases/latest)下载磁盘映像，把 Tether 拖进
   “应用程序”文件夹。需要 macOS 26 和 Apple 芯片，之后会自动更新。也可以
   [从源码构建](README.md#building-from-source)。
2. 打开 Tether，在边栏中选择一台模拟器、Android 模拟器或已连接的设备。使用模拟器需要安装 Xcode，详见
   [系统要求](README.md#requirements)。
3. 想把设备交给编程智能体，就打开 MCP 服务器，然后在 Settings ▸ Agents 中点击智能体旁边的 Connect；详见
   [连接智能体](README.md#connecting-an-agent)。

如果不需要 Mac 应用，只想要 `tether` 命令、MCP 服务器和浏览器页面，可以用 Homebrew 安装并启动主机
（[详见这里](README.md#standalone-cli-and-browser-ui-without-the-mac-app)）：

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

如果装有 Node.js，也可以不安装，直接用 `npx @ldakhoa1/tether` 启动同样的主机。

## 功能

### 为编程智能体而生

- **内置 MCP 服务器，提供 90 多个工具。** 智能体以文本形式的无障碍树读取屏幕（`describe_ui`），按标签或标识符
  点按而不是猜坐标，等待元素出现而不是盲目休眠（`wait_for`），填写表单，批量执行多个步骤，构建并运行工程，读取
  日志和崩溃报告，抓取网络流量，用 CSS 选择器在网页视图中查找元素并读取页面的 HTML 和控制台，读取并修改正在
  运行的 UIKit 视图（通过 [LookinServer](https://github.com/QMUI/LookinServer)），把图片、视频或 Mac
  的摄像头画面送进模拟器的相机，折叠 iPhone Duo，以及设置位置、语言和各项设备设置。
- **主动权在你手里。** 服务器默认关闭，由你打开；它只监听 Mac 上的 Unix 套接字，不监听网络。安装或移除应用、
  删除模拟器、打开 URL、在网页中运行脚本、写入应用的文件等操作都会先征求你的同意。遇到必须由人完成的步骤
  （Face ID、密码、登录、购买）时，智能体会把设备交还给你并等待。两个智能体使用同一台设备时会轮流操作。
- **一键完成配置**，支持 Claude Code、Codex、Cursor、VS Code 和 Antigravity，其他 MCP 客户端可以粘贴一段
  配置。还附带一个智能体技能（skill），教 Claude Code 和 Codex 用好这些工具。

### `tether` 命令

同样的工具，可在 shell、脚本或 CI 中使用：

```sh
tether devices
tether elements                               # 以文本形式读取屏幕
tether tap "Sign In"
tether wait-for "Welcome" --within 20
tether screenshot -o shot.png
tether fold half-open                         # iPhone Duo 模拟器
tether logs --level error --last 60
tether build-run MyApp.xcodeproj --scheme MyApp
tether simulator run -- ./ui-tests.sh         # 为一次任务临时创建的模拟器
tether headless                               # 不显示窗口；在终端里批准操作
```

`tether call <tool> key=value …` 可以调用任何没有专用命令的工具，`tether tools` 会列出全部工具。退出状态码
区分工具失败（1）、Tether 未运行（3）和用户拒绝批准（4），脚本因此可以及时停下而不是反复重试。

### 镜像与操控

- 设备的屏幕实时显示在 Mac 窗口里，并绘制在设备外框之中。
- 点击即点按，拖动即滑动，双指捏合，用 Mac 的键盘输入（Capture Keyboard 会把每一次按键，包括快捷键，都发送
  给设备）。
- 主屏幕、锁屏、音量、Siri 和应用切换器；Apple Watch 模拟器的数码表冠和侧边按钮；旋转；折叠和展开 iPhone
  Duo 模拟器；触摸 Android 模拟器的指纹传感器（需先设置屏幕锁并录入指纹）；缩放，包括按设备的实际物理尺寸显示；只显示屏幕的紧凑窗口。
- 截图和屏幕录制（MPEG-4 或 QuickTime），可以带设备外框，也可以不带。

### iPhone Duo

- 在镜像下方的工具栏上折叠和展开 iPhone Duo 模拟器：Closed、Partially Open 或 Open；按住 Option 时，按钮
  会换成滑块，可以设置任意铰链角度。
- 显示外框时，Duo 使用 Xcode 自带的设备模型绘制（从运行模拟器的那份 Xcode 中读取），折叠、展开以及在两块
  屏幕之间切换的效果与 Device Hub 一致，展开和合上时比例相同。没有这个模型时，展开的 Duo 会画成在铰链处弯折
  的样子。镜像显示当前点亮的那块屏幕（外屏或内屏），方向始终是正的。
- 点击、触摸和“屏幕文本”都跟随当前点亮的屏幕，所以无论在哪一半，点按都会落在指针下方所画的位置。
- 智能体和脚本也可以折叠它（`tether fold half-open`，或以度数指定铰链角度），并会被告知正在使用哪块屏幕。
  折叠功能需要 Xcode 27 或更高版本。

<p align="center">
  <img src="App/Screenshots/duo-fold.gif" width="600" alt="Tether 中的 iPhone Duo 模拟器从外屏展开到内屏，然后再次合上">
</p>

### 所有设备一个列表

- 真实的 iPhone 和 iPad，iOS、iPadOS 和 watchOS 模拟器，以及 Android 模拟器，都在同一个边栏里，支持排序、
  筛选和可折叠的分组。
- 不用打开 Xcode 就能创建、启动、关闭和删除模拟器。
- 无法使用的设备会说明原因和解决办法（未配对、未打开开发者模式、重启后尚未解锁、不在连接范围内）。

### 镜像旁边的检查器

| 标签页 | 作用 |
| --- | --- |
| Info | 型号、系统版本、连接方式、标识符，以及镜像的运行情况（引擎、分辨率、帧率）。 |
| Device Settings | 外观、Liquid Glass、文字大小、无障碍选项、模拟位置和路线回放、语言和地区；Android 模拟器的电池（电量、充电器、状态、健康）、整个网络连接的速度和延迟，蜂窝网络（数据和语音状态、信号强度），以及让它收到来电和短信；还有运行中模拟器的快照：以一个名称保存当前状态，确认后载入或删除快照。 |
| Apps | 已安装的应用；拖入 `.app`、`.ipa` 或 `.apk` 即可安装；启动、终止、卸载；下载应用的数据。 |
| Reports | 系统日志，可按进程和级别筛选，可暂停和跟随；崩溃报告会被概括为异常信息和崩溃的线程。 |
| Network | 通过 Tether 自带的代理记录 HTTP 和 HTTPS 流量；状态、耗时、大小、请求头和正文；导出 HAR 和 cURL；让流量变慢或失败（3G、离线、自定义延迟和带宽，可只针对部分主机）。 |
| Build & Run | 把 Xcode 工程构建到设备上并运行，带构建历史：次数、中位耗时、全量与增量对比、失败记录。 |
| App Actions | 发送推送通知、授予或撤销权限、覆盖状态栏、重置钥匙串。 |
| Accessibility | 检查屏幕上缺失的标签、过小的触控目标、对比度过低的文字、没有标签的图片和重复的标签，在最大字号下也会检查；显示 VoiceOver 的朗读顺序。 |
| Agent | MCP 服务器的开关、已连接的智能体，以及它们在这台设备上做过的事。 |

### 检查视图和网页

- **View Inspector**（Device ▸ Inspect Views…）：把前台应用一层层拆开，以透视 3D 或平面 2D 显示，带大纲和
  可搜索的属性检查器。折叠一个分支可以把它的内容合并到同一个画布平面上（可能时由应用绘制成一张图），在画布上
  双击则可以把它展开。按住 Option 并指向另一个视图，可以量出它与所选视图之间的距离；右键点按视图可以聚焦到它、
  把它从画布上隐藏，或拷贝它的类名或文本。
  - 在 iPhone 和 iPad 模拟器上，只要让 Tether 重新启动应用（Relaunch to Inspect），就能看到任何应用的真实
    视图，应用无需集成 SDK：UIKit 视图及其 Auto Layout 约束，以及 SwiftUI 界面的宿主视图和绘制图层。
  - 集成了 [LookinServer](https://github.com/QMUI/LookinServer) 的应用会通过它来读取。
  - 对于没有由 Tether 重新启动的应用，窗口会先询问，也可以改为显示应用的无障碍元素。系统应用、其他模拟器、
    Android 模拟器以及 Tether 可以操控的真机同样显示无障碍元素，每个元素都配有它在屏幕上对应的那部分画面。
  - 浏览器页面中也有（More Actions ▸ Inspect Views…，只读）：集成了 LookinServer 的应用以 3D 或 2D 显示，
    带大纲和属性；其他应用和设备则显示从截图中裁出的无障碍元素。
    画布与 Mac 上一样跟随大纲（折叠的分支是一张图，双击可展开或聚焦），按住 Option 可测量所选视图到指针下
    视图的距离，辅助点按可以聚焦某个视图、把它从画布上隐藏，或拷贝它的类名或文本。
- **Web Inspector**（Device ▸ Inspect Web Views…）：Web Views 窗口按应用列出 iPhone 或 iPad 模拟器上的
  Safari 页面和可检查的网页视图，并在 Tether 的窗口中为其中任何一个打开 Safari 自带的 Web Inspector。
  检查器的元素选取器可以在镜像上使用：在设备屏幕上移动指针会高亮指针下方的元素，点击即可选中。应用内的网页
  视图需要应用设置了 `isInspectable` 才会列出。

### 更多

- **远程**：配套的 iPhone 和 iPad 应用（位于 [`iOS/`](iOS)）可以通过网络镜像并操控 Mac 上的设备。用配对码、
  二维码或链接配对。
- **主题**：内置 27 套配色主题，也可以用自己的主题，以 JSON 文件导入和导出。
- **导出诊断信息**用于报告问题，其中的姓名、路径和设备标识符都会被抹去。
- 没有数据统计，不需要账号。Tether 唯一会主动访问的服务器是 GitHub，用来检查更新。

## 其余内容

截图、各类设备支持情况对照表、系统要求、连接智能体的步骤、从源码构建的方法以及项目结构，请见
[英文 README](README.md)。

Tether 是自由软件，以 [GNU 通用公共许可证第 3 版](LICENSE)发布。

如果 Tether 对你有用，欢迎在 [GitHub 上点一颗星](https://github.com/ldakhoa/tether)，让更多人看到它。
