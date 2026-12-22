<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="128" height="128" alt="Tether 的应用图标：一只白色山羊从蓝色图纸的边缘探出头来">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  面向移动开发者和编程智能体的一站式设备应用。<br>
  在 Mac 或浏览器中镜像并操控 iOS 和 Android 的设备与模拟器，<br>
  还能把同一批设备交给你的编程智能体，你在一旁看着它干活。
</p>

<p align="center">
  <a href="https://github.com/ldakhoa/tether/actions/workflows/core.yml"><img src="https://github.com/ldakhoa/tether/actions/workflows/core.yml/badge.svg" alt="Checks of the Rust core"></a>
  <a href="https://github.com/ldakhoa/tether/releases/latest"><img src="https://img.shields.io/github/v/release/ldakhoa/tether" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/ldakhoa/tether" alt="License: GPL-3.0"></a>
</p>

<p align="center">
  <a href="README.md">English</a> · 简体中文 · <a href="README.ja.md">日本語</a>
</p>

<p align="center">
  <a href="https://github.com/ldakhoa/tether/releases/latest"><b>下载</b></a> ·
  <a href="https://tethercli.space/">网站</a> ·
  <a href="#安装">安装</a> ·
  <a href="#功能">功能</a> ·
  <a href="README.md#screenshots">截图</a> ·
  <a href="README.md#what-works-where">各类设备支持情况</a> ·
  <a href="README.md#connecting-an-agent">连接智能体</a> ·
  <a href="README.md#standalone-cli-and-browser-ui-without-the-mac-app">独立 CLI 与浏览器</a> ·
  <a href="README.md#guides">指南</a> ·
  <a href="README.md#building-from-source">从源码构建</a>
</p>

<p align="center">
  <a href="https://tethercli.space/media/tether-one-take-1080p.mp4">
    <img src="https://tethercli.space/assets/tether-one-take-finale.webp" width="100%" alt="观看 Tether 演示（1 分 20 秒）"><br>
    <b>▶ 观看 Tether 演示（1 分 20 秒）</b>
  </a>
</p>

<p align="center">
  <a href="https://tethercli.space/#film">观看带字幕的视频</a> ·
  <a href="https://tethercli.space/live/?tour=1&amp;theme=dark&amp;appearance=light"><b>在浏览器中体验交互演示</b></a><br>
  演示使用模拟设备。最新的控制功能见 <a href="https://github.com/ldakhoa/tether/tree/main">main</a> 分支。
</p>

<p align="center">
  <b>每段 10 秒</b> ·
  <a href="https://tethercli.space/media/checkout.mp4">排查预订错误</a> ·
  <a href="https://tethercli.space/media/fold-gesture.mp4">折叠与手势</a> ·
  <a href="https://tethercli.space/media/simulator-inputs.mp4">模拟器输入</a> ·
  <a href="https://tethercli.space/media/record-replay.mp4">录制与回放</a>
</p>

Tether 是一款免费、开源的 Mac 一站式设备应用。它把设备的屏幕显示在 Mac 的窗口里，让你直接点按和输入，并把开发
应用时常用的工具（日志、崩溃报告、网络流量、Build & Run、无障碍检查、视图层级）放在旁边的检查器中。同一批设备还
通过 Model Context Protocol（MCP）服务器开放给 Claude Code、Codex、Cursor 等 AI 编程智能体，通过 `tether`
命令开放给脚本和 CI；凡是有风险的操作，都要先经你批准。

在自己的 Mac 上，Tether 可以作为 Xcode Device Hub 的替代品，你的智能体也能使用同一批设备。在智能体构建和测试应用的
云端 Mac 上，`tether serve` 不需要 Mac 应用也能运行：通过 Tailscale 或 SSH 隧道，在笔记本电脑的浏览器里打开它的
设备，不必把分支拉到本地再构建一次（见[独立 CLI 与浏览器](README.md#standalone-cli-and-browser-ui-without-the-mac-app)）。
对于团队协作，自托管的 [Tether Fleet](#tether-fleet) 可将一台或多台 Mac 聚合到一个浏览器地址下，提供构建上传、审阅、
实时设备会话和 [YAML 测试流程](#yaml-测试流程)。

> Tether 还很年轻。模拟器的功能最完整；真机和 Android 模拟器支持的功能少一些
> （见 [各类设备支持情况](README.md#what-works-where)）。

> 本页只翻译了简介、安装和功能列表，内容以[英文 README](README.md) 为准；应用界面目前只有英文，所以菜单和按钮
> 的名称保留原文。

## 安装

1. 从[最新发布](https://github.com/ldakhoa/tether/releases/latest)下载磁盘映像，把 Tether 拖进
   “应用程序”文件夹，或者运行 `brew install --cask ldakhoa/tether/tether`。需要 macOS 26 和
   Apple 芯片，之后会自动更新。也可以[从源码构建](README.md#building-from-source)。
2. 打开 Tether，在边栏中选择一台模拟器、Android 模拟器或已连接的设备。使用模拟器需要安装 Xcode，详见
   [系统要求](README.md#requirements)。
3. 想把设备交给编程智能体，就打开 MCP 服务器，然后在 Settings ▸ Agents 中点击智能体旁边的 Connect，或者手动
   添加：

   ```sh
   claude mcp add --scope user tether -- /Applications/Tether.app/Contents/MacOS/tether-mcp
   ```

   其他智能体的添加方法见[连接智能体](README.md#connecting-an-agent)。

想在安装任何东西之前先看看：在装有 macOS 26 和 Node.js 的 Apple 芯片 Mac 上，一条命令（[npm 包](https://www.npmjs.com/package/@tether-cli/tether)）即可启动带虚构设备的
Tether 主机，不需要 Xcode 或模拟器，并打印出浏览器页面的链接：

```sh
npx @tether-cli/tether serve --demo
```

不用 Mac 应用，只需要 `tether` 命令、MCP 服务器和浏览器页面？用 Homebrew 安装并启动主机：

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

见[不使用 Mac 应用的独立 CLI 与浏览器界面](README.md#standalone-cli-and-browser-ui-without-the-mac-app)。

## 功能

### 为编程智能体而生

- **面向 iOS 模拟器、Android 模拟器和真机的 MCP 服务器，提供 150 多个工具。** 智能体以文本形式的无障碍树读取
  屏幕（`describe_ui`），按标签或标识符点按而不是猜坐标，等待元素出现而不是盲目休眠（`wait_for`）。精确的标签和
  标识符在本地直接解析；在独立 Mac 上，还可以按需开启 [Jev 点击路由](Core/README.md#tap-routing)（默认关闭），在
  iOS 模拟器上根据单个意图（`intent`）匹配可见按钮。它填写表单，批量执行多个步骤，在你于设置或浏览器页面中允许后
  把用文字描述的目标交给它自己的小模型完成，构建并运行工程，读取日志和崩溃报告，抓取网络流量，检查网页视图和
  运行中的 UIKit 视图，把图片、视频或 Mac 摄像头的画面送进模拟器的相机，折叠 iPhone Duo，以及设置位置、语言和
  设备设置。[工具参考](Core/crates/tether-cli/skill/tether/reference.md)列出了全部工具。
- **主动权在你手里。** 服务器默认关闭，由你打开；它监听 Mac 上的 Unix 套接字，不监听网络。安装或移除应用、
  删除模拟器、打开 URL、在网页中运行脚本、写入应用的文件等类似操作都会先征求你的同意。遇到必须由人完成的步骤
  （Face ID、密码、登录、购买）时，智能体会把设备交还给你并等待。两个智能体使用同一台设备时会轮流操作。
- **一键完成配置**，支持 Claude Code、Codex、Cursor、VS Code 和 Antigravity，其他 MCP 客户端可以粘贴一段
  配置。还有一个智能体技能（skill），教 Claude Code 和 Codex 用好这些工具。
- **审阅智能体做出的界面。** 冻结屏幕，在上面画带编号的批注（每条批注会吸附到其下方的元素），再以文本连同
  标注后的截图和裁剪图发给智能体。智能体也可以请求审阅并等待你的答复，然后在修好每条批注后将其关闭。

<p align="center">
  <img src="App/Screenshots/agent-sign-in.webp" width="900" alt="一段录屏：Tether 的主窗口正在镜像一台运行示例订房应用的 iPhone 模拟器。智能体通过 tether 命令以文本形式读取登录界面，填写邮箱和密码，点按 Sign in，然后等待小屋的详情页出现。每一次调用都显示在镜像旁的 Agent 标签页中，镜像上方的横幅标明该智能体的名称。">
</p>

#### 点击并确认结果需要多久？

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="Tools/TapTiming/tap-times-zh-CN-light.svg">
    <img src="Tools/TapTiming/tap-times-zh-CN-dark.svg" width="900" alt="确认一次点击的中位耗时，按测试划分。ID 点击并确认新标签：Tether MCP (3018d1d3) 162.5 毫秒，WebDriverAgent 17.3.2 366.4 毫秒（慢 2.3 倍），Appium 4.1.0 375.4 毫秒（慢 2.3 倍），XcodeBuildMCP 2.7.0 1,758.3 毫秒（慢 10.8 倍）。元素引用点击并读取新界面：Tether MCP (3018d1d3) 227.9 毫秒，WebDriverAgent 17.3.2 417.8 毫秒（慢 1.8 倍），Appium 4.1.0 418.8 毫秒（慢 1.8 倍），XcodeBuildMCP 2.7.0 1,427.5 毫秒（慢 6.3 倍）。坐标点击并读取新界面：Tether MCP (3018d1d3) 215.9 毫秒，WebDriverAgent 17.3.2 427.6 毫秒（慢 2.0 倍），Appium 4.1.0 439.3 毫秒（慢 2.0 倍）。">
  </picture>
</p>

每条为在 M5 Pro 上使用 iOS 27.0 的 iPhone 17 模拟器预热后 20 次点击的**中位耗时（毫秒）**，
条后的倍数是该客户端与同一测试中 Tether 的耗时之比。应用记录下点击、且返回结果显示新标签时，
才算一次确认的点击。ID 测试只确认新标签，另外两项测试读取完整界面。WebDriverAgent 和 Appium
的空闲和动画等待时间设为零；使用默认等待设置时，每次点击要多花 268 到 282 毫秒。XcodeBuildMCP
不能按标识符查找元素，因此它的 ID 测试时间包含一次界面读取；按元素引用点击时它使用按住 40 毫秒的
`touch`，它也不支持按坐标点击。计时不包括会话启动和模型推理。

Tether 的每次点击会按住 60 毫秒（开关需要这样才能响应），点击元素前还会向设备确认该点位上是哪个
元素。为获取新的元素引用而先读取界面，会让一次点击多花约 80 毫秒。Tether 在 Android 15 模拟器上
比等待时间设为零的 Appium 慢：通过元素引用点击并读取新界面需要 402.4 毫秒，Appium 为 57.5 毫秒
（使用默认等待设置时为 546.8 毫秒）；读取“设置”应用的界面需要 22.9 毫秒，Appium 为 19.5 毫秒。

连续点击六次，每次都确认，最后读取完整界面，每种方式各测六轮：Tether 一次批处理为 **1.24 秒**，
CLI 流式回放为 **1.23 秒**，WebDriverAgent 为 **2.26 秒**，Appium 为 **2.30 秒**，XcodeBuildMCP
为 **8.54 秒**。嵌套视图和 WebKit 可能需要更多时间。[复现测试](Tools/TapTiming/README.md)，
或在[基准测试](docs/benchmarks.md#one-confirmed-tap)（英文）中查看全部数字和 p95。

智能体完成整个任务（包括模型思考）所需的时间见[智能体任务耗时](docs/benchmarks.md#agent-task-timings)（英文）：
三种智能体在改进前后、使用 `run_steps` 以及使用 `run_goal` 时的对比，并附有并排运行的录屏。

### `tether` 命令

同样的工具，可在 shell、脚本或 CI 中使用：

```sh
tether devices
tether elements --refs                        # 以文本形式读取屏幕，带 @eN 元素引用
tether tap @e2 --settle                       # 点按，等界面稳定后给出差异
tether wait-for "Welcome" --within 20
tether screenshot -o shot.png
tether record start --index                   # 录屏，并附带帧与输入的时间线文件
tether logs --level error --last 60
tether network requests --status error        # 记录下的 HTTP 和 HTTPS 流量
tether audit --largest-text                   # 这一屏上的无障碍问题
tether build-run MyApp.xcodeproj --scheme MyApp
tether simulator run -- ./ui-tests.sh         # 为一次任务临时创建的模拟器
tether headless --device-set /tmp/sims        # 不显示窗口；在终端里批准操作
```

每个工具都有自己的命令，`tether tools` 会列出全部。退出状态码能区分工具失败、Tether 未运行、用户拒绝批准和无人
可以批准，脚本因此可以停下而不是反复重试。`tether tunnel` 可以从另一台机器使用同样的工具。
[`tether` 命令](docs/cli.md)介绍了更多命令、退出状态码，以及在终端中如何请求批准。

### YAML 测试流程

- **声明式移动端流程**：编写并运行 [YAML 流程](docs/flows.md)（`tether flow check`、`tether flow run`），支持
  具名动作、元素校验以及经批准后[清除单个应用的数据](docs/flows.md#clearing-one-app)，也可以
  [离线导入现有的移动端 YAML 测试套件](docs/flows.md#import-a-mobile-yaml-suite)。
- **录制与验证**：[在浏览器中录制流程](docs/flows.md#capture-a-flow-in-the-browser)或
  [记录集群智能体的操作](docs/flows.md#capture-a-fleet-agents-steps)，实时查看验证过程，并选择是否与观看者共享已验证
  的 YAML 文件。
- **集群并行运行**：[在集群中并行测试同一个构建](docs/flows.md#run-on-a-fleet)，将流程分配给多台 iOS 模拟器或
  Android 模拟器，在 Mac 繁忙时自动等待资源；在 iOS 和 iPadOS 18.5 或更高版本上，可为每次运行选择模拟器启动的后台服务
  （更改选择会重启模拟器）。
- **报告与视频**：通过集群与团队共享运行报告和只读实时画面，或[录制无声的流程视频](docs/run-videos.md)并
  [按步骤回放](docs/fleet-runs.md#play-a-flow-video)。

### Tether Fleet

- **团队自托管中心**：运行 `tether-hub`（或 `tether hub`，支持 macOS 与 Linux），团队成员打开一个地址即可上传构建、
  审阅结果，并在浏览器中打开模拟器（一机一人，端到端加密远程会话）。详见[与团队共享模拟器](docs/team-simulators.md)与
  [集群工作原理](docs/fleet.md)。
- **穿透防火墙接入 Mac**：Mac 通过 **Settings ▸ Remote** 或 `tether serve --hub` 主动连向中心，上报负载并执行准入
  限制。手动测试时，可从 Mac 应用中[逐台共享通过 USB 连接的真机](docs/fleet-macs.md#real-devices)。
- **智能体、CI 与一次性工作节点**：签发权限受控的令牌，允许
  [集群中的智能体](docs/fleet-device-control.md#control-a-virtual-device-from-an-agent)操控虚拟设备，运行
  [一次性专用工作节点](docs/fleet-disposable-workers.md)，并发送[审阅 Webhook](docs/review-hooks.md)。
- **Linux / macOS CI 轻量客户端**：[安装 `tether-fleet`](docs/fleet-cli.md) 即可上传构建、运行流程并提供集群 MCP 服务，
  无需安装 Mac 主机程序。

### 镜像与操控

- 设备的屏幕实时显示在 Mac 窗口里，并绘制在设备外框之中；
  也可以显示在支持 Kitty 图形协议的终端里（`tether watch`），同样带外框，并可用工具栏、设备列表、检查器、点击、滚动、输入、缩放和录屏来操控。
- 点击即点按，拖动即滑动，双指捏合，用 Mac 的键盘输入（Capture Keyboard 会把每一次按键，包括快捷键，都发送
  给设备）。Command-C、X 和 V 在设备上拷贝和粘贴；Send Clipboard 和 Get Clipboard 在设备和 Mac 之间传递文本。
- 在 iPhone 或 iPad 模拟器的镜像上从底部边缘向上拖动即可回到主屏幕，在 iPhone Duo 内屏的底部同样适用。
- 主屏幕、锁屏、音量、Siri 和应用切换器；Apple Watch 模拟器的数码表冠和侧边按钮；旋转；折叠和展开 iPhone
  Duo 模拟器和可折叠的 Android 设备；触摸 Android 模拟器的指纹传感器（需先设置屏幕锁并录入指纹）；只显示屏幕的
  紧凑窗口。
- 就地缩放镜像、使其适应窗口，或按设备的实际物理尺寸显示。镜像超出画布时，按住 Option–Command 拖动即可平移。
- 设备画布（Mac 应用和浏览器页面均可使用）：多台设备并排放在同一画布上，每台都实时显示并可就地操控；按实际尺寸比例排成一行，可移动、调整大小，并一起缩放。
- 截图和屏幕录制（MPEG-4 或 QuickTime），可以带设备外框，也可以不带。

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="App/Screenshots/canvas-light.png">
    <img src="App/Screenshots/canvas-dark.png" width="900" alt="Tether 的设备画布：一块 Apple Watch、一台 iPad、一部 iPhone 和一部 Android 手机按实际尺寸比例并排摆放，每台都显示示例订房应用。手表处于选中状态，检查器显示它的详细信息。">
  </picture>
</p>

### iPhone Duo

- 在镜像下方的工具栏上折叠和展开 iPhone Duo 模拟器：Closed、Partially Open 或 Open，或用滑块设置任意铰链
  角度。
- 它使用 Xcode 自带的设备模型绘制，折叠、展开以及在两块屏幕之间切换的效果与 Device Hub 一致。镜像显示当前
  点亮的那块屏幕，点击、触摸和“屏幕文本”都跟随它。
- 智能体和脚本也可以折叠它（`tether fold half-open`，或以度数指定铰链角度）。折叠功能需要 Xcode 27 或更高
  版本。

<p align="center">
  <img src="App/Screenshots/duo-fold.webp" width="900" alt="Tether 的主窗口中选中了一台显示示例订房应用的 iPhone Duo：Duo 从外屏展开到内屏，同时转为横向，然后再次合上">
</p>

### 所有设备一个列表

- 真实的 iPhone、iPad 和 Android 设备（USB 和无线调试），iOS、iPadOS 和 watchOS 模拟器，以及 Android
  模拟器（手机、平板、书本式折叠屏和翻盖式折叠屏），都在同一个边栏里，支持排序、筛选和可折叠的分组。
- 不用打开 Xcode 或 Android Studio 就能创建、重命名、启动、关闭和删除模拟器和 Android 模拟器。Android 模拟器
  还可以编辑、复制、抹掉和冷启动，运行中的可以保存和载入快照。缺少共享缓存的模拟器运行时会被标出，Tether
  可以构建该缓存。智能体在删除、抹掉或构建缓存之前必须征得你的同意。
- 无法使用的设备会说明原因和解决办法（未配对、未打开开发者模式、USB 调试未授权、重启后尚未解锁、不在连接
  范围内）。

### 镜像旁边的检查器

| 标签页 | 作用 |
| --- | --- |
| Info | 型号、系统版本、连接方式、标识符，以及镜像的运行情况（引擎、分辨率、帧率）。 |
| Device Settings | 外观、Liquid Glass、文字大小、无障碍选项（减弱动态效果、慢速动画、高对比度、颜色滤镜）、音量、模拟位置和路线回放、语言和地区。Android 模拟器另有电池、网络速度、蜂窝网络、来电和短信，以及快照。 |
| Apps | 选择 **Add Apps…**，或把构建产物拖到设备镜像或 Apps 标签页上即可安装。为所选 Apple 设备构建的用 `.app` 或 `.ipa`，Android 用 `.apk`。启动、终止、卸载，或下载应用的数据。 |
| Reports | 系统日志，可按进程和级别筛选，可暂停和跟随；崩溃报告会被概括为异常信息和崩溃的线程。 |
| Network | 有两个来源的网络检查器。Proxy 抓取 HTTP 和 HTTPS 的请求头与正文，导出 HAR 和 cURL，并能让流量变慢或失败。App Metrics 实时显示 iOS 模拟器上[选择启用](Packages/TetherNetworkMetrics/README.md)的 Debug 应用的 URLSession 摘要。 |
| Build & Run | 把 Xcode 或 Android Gradle 工程构建到设备上并运行，带构建历史：次数、中位耗时、全量与增量对比、失败记录。 |
| App Actions | 发送推送通知（iOS 模拟器）、授予或撤销运行时权限、覆盖状态栏、重置钥匙串（iOS 模拟器）。 |
| Accessibility | 检查屏幕上缺失的标签、过小的触控目标、对比度过低的文字、没有标签的图片和重复的标签，在最大字号下也会检查；按 VoiceOver 的朗读顺序逐一走查屏幕，为每个元素描边、点按并朗读出来。 |
| Agent | MCP 服务器的开关、已连接的智能体，以及它们在这台设备上做过的事。 |
| Review | 在冻结的屏幕上为智能体画出的批注（Device ▸ Review Screen，⇧⌘A），以及仍有未解决批注的已保存审阅。 |

### 检查视图和网页

- **View Inspector**（Device ▸ Inspect Views…）：把前台应用的视图层级一层层拆开，以透视 3D 或平面 2D 显示，
  带大纲、可搜索的属性检查器，还能测量视图之间的距离。在 iPhone 和 iPad 模拟器上，它显示任何由 Tether 为检查
  而重新启动的应用的真实视图，应用无需集成 SDK：UIKit 视图及其 Auto Layout 约束，以及 SwiftUI 界面的宿主视图
  和绘制图层。其他应用和设备显示它们的无障碍元素。
- **Web Inspector**（Device ▸ Inspect Web Views…）：列出 iPhone 或 iPad 模拟器上的 Safari 页面和可检查的
  网页视图，并在 Tether 的窗口中为其中任何一个打开 Safari 自带的 Web Inspector，带可在镜像上使用的元素选取器。

[检查视图和网页](docs/inspecting.md)说明了每类应用和设备显示什么。

### 通过浏览器或 iPhone

- **浏览器页面，无需安装任何东西**：Settings ▸ Remote ▸ Open in Browser 打开一个页面，可镜像并操控 Mac 上的
  设备，一次一台，或排成实时网格。它能创建和管理模拟器与 Android 模拟器，镜像旁边还有调试工具：应用、报告、
  网络抓取、设备设置、无障碍检查、网页视图、View Inspector，以及智能体正在做什么。在 Mac 上开启后，它还能播放
  模拟器或 Android 模拟器的声音。它用配对码配对，可以从另一台
  机器通过本地网络、SSH 转发或隧道打开。
- **配套的 iPhone 和 iPad 应用**（位于 [`iOS/`](iOS)）通过网络镜像并操控 Mac 上的设备。用配对码、二维码或
  链接配对，也可以不用 Mac 直接体验内置演示。

[远程控制](docs/remote.md)介绍了该页面的全部功能和访问它的各种方式。

### 更多

- **主题**：内置 29 套配色主题，也可以用自己的主题，以 JSON 文件导入和导出。浏览器页面提供同样的内置主题。
- **导出诊断信息**用于报告问题，其中的姓名、路径和设备标识符都会被抹去。
- 没有数据统计，不需要账号。Tether 唯一会主动访问的服务器是 GitHub，用来检查更新。

## 其余内容

以下内容请见英文 README（`docs/` 下的指南也是英文的）：

- [截图](README.md#screenshots)
- [各类设备支持情况](README.md#what-works-where)
- [系统要求](README.md#requirements)
- [连接智能体](README.md#connecting-an-agent)
- [独立 CLI 与浏览器界面](README.md#standalone-cli-and-browser-ui-without-the-mac-app)
- [指南](README.md#guides)
- [从源码构建](README.md#building-from-source)
- [许可证](README.md#license)

Tether 是自由软件，以 [GNU 通用公共许可证第 3 版](LICENSE)发布。

如果 Tether 对你有用，欢迎在 [GitHub 上点一颗星](https://github.com/ldakhoa/tether)，让更多人看到它。
