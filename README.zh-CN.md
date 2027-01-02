<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="88" height="88" alt="Tether 的应用图标：一只白色山羊从蓝色图纸的边缘探出头来">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  <b>Tether for Mac</b> 可以镜像 iOS 和 Android 设备的屏幕。你可以亲自操控设备，也可以通过 MCP 交给编程智能体操作。<br>
  使用 <a href="#tether-fleet"><b>Tether Fleet</b></a>，只需一台 Mac 就能为整个团队搭建 iOS 和 Android 测试环境。
</p>

<p align="center">
  <a href="README.md">English</a> · 简体中文 · <a href="README.ja.md">日本語</a>
</p>

<p align="center">
  <a href="https://github.com/ldakhoa/tether/releases/latest"><b>下载</b></a> ·
  <a href="https://tethercli.space/live/?tour=1&amp;theme=dark&amp;appearance=light"><b>在浏览器中体验交互演示</b></a> ·
  <a href="#tether-fleet">Tether Fleet</a> ·
  <a href="https://tethercli.space/">tethercli.space</a>
</p>

<p align="center">
  <a href="https://tethercli.space/?play=1#film">
    <img src="https://tethercli.space/assets/tether-one-take-finale.webp" width="100%" alt="观看 Tether 演示（1 分 20 秒）"><br>
    <b>▶ 观看 Tether 演示（1 分 20 秒）</b>
  </a>
</p>

<p align="center">
  交互演示使用模拟设备和示例应用 Lakeside。
</p>

## 安装

收到 Fleet 邀请后，可以直接[在浏览器里加入团队](docs/team-simulators.md#join-your-team)，无需安装。

**没有 Mac？** 让云端的 Codex 或 Claude Code 构建一个 SwiftUI 应用或游戏，并在 Tether 中打开。它在浏览器里运行，不需要 Mac、连接设备、下载或 Fleet。[了解 Tether Preview](#tether-preview) · [给智能体的步骤](Tools/tether-preview/swiftui/README.md#from-a-cloud-session)

安装 Tether for Mac 需要搭载 **Apple 芯片、运行 macOS 26 或更高版本的 Mac**。[下载 Tether](https://github.com/ldakhoa/tether/releases/latest) 并拖到「应用程序」文件夹，或用 Homebrew 安装。

```sh
brew install --cask ldakhoa/tether/tether
```

打开 Tether，在侧边栏选择模拟器或已连接的真机。你可以直接在镜像画面上点击、滑动和输入文字。

如果只用浏览器页面，安装命令行工具即可。它们不需要 Mac 应用，也适合远程 Mac 和 CI 环境。[了解如何在没有 Mac 应用时使用 Tether](docs/standalone.md)。早期版本也可以[在 Linux 上](docs/standalone.md#on-linux)控制专用 Android 模拟器和 iOS 模拟器。

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

## 在 Mac 和浏览器中都很流畅

Tether 在 Mac 应用和浏览器中都能以最高 **60 fps** 镜像设备屏幕。你可以在同一张[画布](docs/remote.md#the-canvas)上用最多九台设备同时测试同一个应用。

<picture>
  <source media="(max-width: 680px) and (prefers-color-scheme: light)" srcset="App/Screenshots/browser-canvas-compact-light.webp">
  <source media="(max-width: 680px)" srcset="App/Screenshots/browser-canvas-compact-dark.webp">
  <source media="(prefers-color-scheme: light)" srcset="App/Screenshots/browser-canvas-light.webp">
  <img src="App/Screenshots/browser-canvas-dark.webp" width="100%" alt="iPhone 17、Pixel 9（Android）、iPad、Apple Watch 和 iPhone Duo 同时显示 Lakeside。左侧是设备列表，右侧检查器中展开了 iPhone Duo 的折叠控制选项。">
</picture>

在画布上同时显示[四台演示设备](docs/benchmarks.md#in-the-app)时，Mac 应用每秒向 macOS 提交 **60 帧** 用于显示。 在[单独使用一台 iPhone 模拟器的测试](docs/benchmarks.md#the-browser-page)中，从点击到同一台 Mac 上的 Chrome 显示结果，耗时中位数为 **28 毫秒**。

## Tether Preview

**没有 Mac，也能在浏览器中构建和使用 SwiftUI 应用。**

Tether 把 Swift 源代码编译成 WebAssembly，并在浏览器标签页里的 iPhone、iPad 或 iPhone Duo 上打开应用。借助热重载，每次修改都会载入正在运行的应用。大多数修改会让应用停留在当前界面，并保留状态。

![Lakeside 在 Tether Preview 的 iPhone 上运行。修改源代码后，按钮颜色改变，出现选择入住晚数的控件，按钮上也显示晚数。应用保留了已选的 5 晚。](App/Screenshots/preview-hot-reload.webp)

应用运行时，先后保存了三次源代码修改。画面为实时录制。

- **Claude Code 网页版：** [添加一次插件](Tools/tether-preview/claude-plugin/README.md#set-up-once)，然后说 “Preview my app in Tether on iPhone Duo.”
- **Codex Cloud：** 要使用热重载，请让 Codex [设置 Tether 自己的编译器](Tools/tether-preview/swiftui/README.md#set-up-once)，并使用 `--browser` 运行 [`build.py watch`](Tools/tether-preview/swiftui/README.md#see-each-edit-in-the-running-app)。[Tether Preview 插件](Tools/tether-preview/README.md#with-the-tether-preview-plugin)也能打开应用，但它使用 Codex 的编译器，每次修改都需要重新构建。
- **自己的 Linux 电脑：** [设置编译器](Tools/tether-preview/swiftui/README.md#set-up-once)，然后[监视源代码](Tools/tether-preview/swiftui/README.md#see-each-edit-in-the-running-app)。

应用界面由独立实现的 SwiftUI 绘制，不是 Apple 的 SwiftUI，只支持部分 API。应用使用的 Swift 软件包会一起编译，但只提供二进制文件或宏的软件包除外。发布前，请在模拟器中检查应用。[全部限制](Tools/tether-preview/swiftui/README.md#limits)

## Tether Fleet

**用一台 Mac 搭建团队共享的设备实验室。**

在这台 Mac 上运行 Fleet、iOS 模拟器和 Android 模拟器。受邀的同事可以直接在浏览器中选择设备并测试应用，即使用的是 Windows 或 Linux 也可以。

**[部署 Fleet](docs/team-simulators.md#set-up-a-fleet)** · [试用示例构建](https://tethercli.space/fleet/#testing)（无需登录）

<a href="https://tethercli.space/fleet/#how-it-works">
  <picture>
    <source media="(max-width: 680px) and (prefers-color-scheme: light)" srcset="App/Screenshots/fleet-host-compact-light.webp">
    <source media="(max-width: 680px)" srcset="App/Screenshots/fleet-host-compact-dark.webp">
    <source media="(prefers-color-scheme: light)" srcset="App/Screenshots/fleet-host-light.webp">
    <img src="App/Screenshots/fleet-host-dark.webp" width="100%" alt="一台 Mac 托管 Fleet。通过同一个网址，Windows 用户可以操作 iOS 模拟器，Linux 用户可以操作 Android 模拟器。">
  </picture>
</a>

[接入另一台 Mac](docs/fleet-macs.md#adding-macs) 就能同时运行更多设备。团队成员仍然访问原来的网址。

[Device Router](https://tethercli.space/fleet/#how-it-works) 会为[编程智能体](docs/fleet-agents.md)或 [CI 任务](docs/flows.md#run-on-a-fleet)查找空闲设备。如果没有 Mac 能处理请求，请求就会进入队列。

[Tether Fleet](https://tethercli.space/fleet/) 是一款由团队自行部署的开源软件，目前处于测试阶段。 [安全指南](docs/fleet-security.md)

<details>
<summary>同事如何测试你分享的构建</summary>

向同事[分享构建](docs/fleet-pilot.md)。他们可以在浏览器里试用应用，直接在该构建下留言，再把评论链接发给你。

<p align="center">
  <a href="https://tethercli.space/fleet/#review-ios"><img src="App/Screenshots/fleet-review.png" width="600" alt="iPhone 模拟器和测试人员在这个构建下的评论并排显示。"></a>
</p>

在 [30 次本地测试](docs/fleet-benchmarks.md)中，链接每次都打开了正确的评论，耗时中位数为 **103 毫秒**。两个浏览器账号和 Fleet 中心服务运行在同一台配备 24 GB 内存的 M5 Pro Mac 上。

</details>

### 按名称借用设备

在 Mac 上运行 `tether lend` 即可提供临时设备。要借出已有的模拟器，请运行 `tether join`，选中要共享的设备，然后开启 **Agents can control them**。该选项默认关闭。[从另一台电脑借用设备](docs/fleet-lend-and-borrow.md#borrow-a-device)时，还需要设备控制令牌。

```sh
tether borrow "iPhone 17 Pro"
tether return
```

[设备路由器](https://tethercli.space/fleet/#how-it-works)会先查找符合要求的空闲设备。如果没有空闲设备，Fleet 会在允许创建临时设备且 CPU 和内存充足的 Mac 上新建设备。没有合适的 Mac 时，请求会排队等待。临时设备归还后会自动删除。

`join`、`lend`、`borrow` 和 `return` 需要 Tether 0.9.0 或更高版本。[进一步了解借出和借用](docs/fleet-lend-and-borrow.md)

Fleet 默认在 Mac 上运行 iOS 模拟器。单独安装启动器后，智能体也可以使用[一次性 iPhone 工作节点（实验性功能）](docs/fleet-disposable-workers.md#experimental-single-use-iphone-worker)。Android 模拟器也可以运行在 [Linux 机器](docs/fleet-disposable-workers.md#workers-on-a-linux-machine)上。要自行部署 Fleet，请先[设置中心服务器](docs/team-simulators.md)，再[接入智能体和 CI](docs/fleet-agents.md)。

## 精简模拟器

模拟器会运行许多后台服务，你的应用可能从来用不到。对于 iOS 18.5 或更高版本的 iPhone 和 iPad 模拟器，Tether 启动时会省去可选的服务，每台模拟器占用的内存因此减少近 40%。在我们用一台 24 GB 内存的 Mac 做的测试中，能同时运行的模拟器数量翻了一倍。

<picture>
  <source media="(prefers-color-scheme: light)" srcset="Tools/SimulatorCapacity/slim-zh-CN-light.svg">
  <img src="Tools/SimulatorCapacity/slim-zh-CN-dark.svg" width="900" alt="macOS 发出内存警告前能运行的 iPhone 17 模拟器。iOS 26.3：完整 2 台，精简 4 台；iOS 27.0：完整 1 台，精简 2 台。">
</picture>

在一台 24 GB 内存的 Mac 上各测一次。每个色块代表一台模拟器，宽度是它增加的内存占用的中位数。

推送通知、StoreKit、小组件、共享表单、听写和 UI 测试都能正常使用。Siri、iCloud、HealthKit 和 HomeKit 会关闭，Apple 账户登录、聚焦搜索、WeatherKit、通话和 Apple Watch 连接等服务也会关闭。如果应用需要的功能无法使用，请在 Info 标签页中选择 **Restart as Full Simulator**，Tether 会为这台模拟器记住你的选择。

精简模式默认开启，可以在 **Settings ▸ Simulators** 中关闭。[查看测试环境和内存数据](docs/benchmarks.md#slim-simulators)

## 为编程智能体打造

让智能体重现结账时的错误。你可以在镜像画面里看到每次点击，在 Agent 标签页查看对应的工具调用。如果应用需要面容 ID 验证，智能体可以暂停，等你登录。

![智能体在 iPhone 模拟器上登录 Lakeside，Tether 在屏幕旁显示每次工具调用](App/Screenshots/agent-sign-in.webp)

- **由你确认重要操作。** 默认情况下，智能体删除模拟器或安装应用前，Tether 会先征求你的同意。
- **在画面上标注。** 给按钮添加批注，把突出显示该元素的截图发给智能体。
- **边操作边调试。** 重现问题时，直接在镜像画面旁查看网络请求、日志和崩溃报告。
- **测试不同布局。** 更改文字大小、折叠 iPhone Duo 模拟器，或在三维视图中检查界面层级。
- **同时操作多台设备。** 让智能体在 iOS 和 Android 上登录，它会同时在两台设备上执行。
- **重复执行测试。** 在 CI 中用 `tether` CLI 构建应用、按标签点击并保存截图。
- **查看远程构建。** 在浏览器中操作云端 Mac 上的设备，无需在本地重新构建应用。
- **没有 Mac 也能预览 SwiftUI。** 让云端的 Claude Code 或 Codex 在 [Tether Preview](#tether-preview) 中打开你的应用。你可以在浏览器里点击、输入和折叠。在 Claude Code 中，或在 Codex Cloud 和 Linux 上使用 Tether 自己的编译器时，热重载会把每次修改载入正在运行的应用，[Previews 标签页](Tools/tether-preview/swiftui/README.md#open-one-screen-from-its-preview)可以直接打开任意 `#Preview`，还能同时查看一个界面在各种屏幕、深色模式、大号文字和其他语言下的样子。在屏幕上选中一个视图，就能看到[生成它的那行代码](Tools/tether-preview/swiftui/README.md#find-the-code-of-a-view)。也可以在手机上圈出要改的地方，[把备注发给 Claude](Tools/tether-preview/swiftui/README.md#send-notes-from-a-shared-page)。在 GitHub 上，一个 Action 会在[每个拉取请求中显示修改前后的图片](docs/preview-pull-requests.md)。

<details open>
<summary>确认一次点击需要多长时间？</summary>

在 iPhone 17 模拟器上预热后测量 20 次点击，取耗时中位数。每次测量都包含确认应用响应的时间。[查看测试环境、Android 结果和智能体任务耗时](docs/benchmarks.md)。

<picture>
  <source media="(prefers-color-scheme: light)" srcset="Tools/TapTiming/tap-times-zh-CN-light.svg">
  <img src="Tools/TapTiming/tap-times-zh-CN-dark.svg" width="900" alt="Tether MCP 按标识符、元素引用和坐标点击的耗时中位数分别为 162.5、227.9 和 215.9 毫秒。">
</picture>

</details>

## 连接编程智能体

Tether 的 MCP 服务器提供 150 多种工具。智能体可以读取屏幕、按标签点击、等待视图出现，再检查随后发出的网络请求。

1. 在 **Settings ▸ Agents** 中打开 **Enable MCP Server**。
2. 在 Claude Code、Codex、Cursor 或其他支持的客户端旁点击 **Connect**。
3. 在模拟器中打开你的应用，试着对智能体说以下这段话。

> 用 Tether 读取这台模拟器的当前画面，告诉我有哪些按钮，然后截一张图。先不要点击任何内容。

<details>
<summary>手动配置 MCP</summary>

启用服务器后，运行对应客户端的命令。

```sh
claude mcp add --scope user tether -- /Applications/Tether.app/Contents/MacOS/tether-mcp
codex mcp add tether -- /Applications/Tether.app/Contents/MacOS/tether-mcp
```

其他 MCP 客户端可以在配置中添加以下内容。

```json
{
  "mcpServers": {
    "tether": { "command": "/Applications/Tether.app/Contents/MacOS/tether-mcp", "args": [] }
  }
}
```

</details>

智能体首次在模拟器中输入文字时，Tether 会关闭该模拟器上的密码和通行密钥自动填充。你可以在模拟器的「设置 ▸ 通用 ▸ 自动填充与密码」中重新开启。

## 设备支持情况

四类设备都支持屏幕镜像、截图、使用 Xcode 或 Gradle 构建并运行应用，以及查看崩溃报告。

| 设备 | 使用场景示例 |
| --- | --- |
| **iOS 模拟器** | 模拟面容 ID 验证失败、发送推送通知、用视频模拟摄像头输入，或检查 Web 视图。 |
| **iPhone / iPad** | 通过 USB 或 Wi-Fi 测试双指手势、检查辅助功能元素，或通过代理捕获网络请求。 可使用保存在 Mac 上的设备密码（触控 ID 可选），从 Mac、浏览器或命令行解锁设备。 |
| **Android 模拟器** | 结账前保存快照，降低网速、模拟来电，再恢复快照重复测试。 |
| **Android 真机** | 更改应用权限、查看实时日志、检查可调试应用的文件，或查看折叠屏设备的内外屏切换。 |

[查看完整的设备功能对照表、设置要求和限制](docs/devices.md)

<details>
<summary>设置 Apple 和 Android 设备</summary>

- **Apple** — 使用模拟器、构建应用或运行可选的 UI 测试运行器需要 Xcode。请将 iPhone 或 iPad 与 Mac 配对，开启开发者模式，解锁设备，然后在 Mac 应用或[独立运行的浏览器页面](docs/standalone.md#real-iphones-and-ipads)中选择 **Set Up Control…**。
- **Android** — 安装 Android SDK Platform-Tools。使用真机时请授权 USB 调试，使用模拟器时请安装模拟器和系统映像。

iOS 模拟器和 Android 设备支持实时日志，iPhone 和 iPad 真机暂不支持。

</details>

## 使用指南（英文）

- [全部指南](docs/README.md) · [YAML 测试流程](docs/flows.md) · [Fleet CLI](docs/fleet-cli.md)
- [智能体技能](Core/crates/tether-cli/skill/tether) · [MCP 工具参考](Core/crates/tether-cli/skill/tether/reference.md)
- [命令行与脚本](docs/cli.md) · [独立 CLI 和浏览器界面](docs/standalone.md)
- [视图与网页检查](docs/inspecting.md) · [URLSession 指标](Packages/TetherNetworkMetrics/README.md)
- [通过浏览器或 iPhone 远程操控](docs/remote.md) · [架构](docs/architecture.md)
- [截图](App/Screenshots) · [参与贡献](CONTRIBUTING.md)

## 从源码构建

安装 Xcode、[Tuist](https://tuist.dev)、[rustup](https://rustup.rs)、Node.js 22.18 或更高版本和 [pnpm](https://pnpm.io/installation)。在仓库根目录下执行以下命令，使用[项目指定的 Rust 工具链](rust-toolchain.toml)。

```sh
rustup toolchain install --no-self-update
rustup target add aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim wasm32-unknown-unknown
make setup
make run
```

如果浏览器端构建需要匹配的 `wasm-bindgen-cli`，脚本会打印安装命令。只构建 CLI 和浏览器端时，运行 `make standalone`。

## 许可证与致谢

Tether 是遵循 [GPL-3.0](LICENSE) 许可证的免费开源软件。

模拟器输入功能借鉴了 [idb](https://github.com/facebook/idb) ([MIT](Packages/TetherSimulator/NOTICE))的实现。

感谢以下开源项目。
[Sparkle](https://sparkle-project.org) · [UniFFI](https://github.com/mozilla/uniffi-rs) ·
[rmcp](https://github.com/modelcontextprotocol/rust-sdk) · [LookinServer](https://github.com/QMUI/LookinServer)
