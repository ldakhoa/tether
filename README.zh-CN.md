<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="88" height="88" alt="Tether 的应用图标：一只白色山羊从蓝色图纸的边缘探出头来">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  Mac 和浏览器上的一站式设备应用。<br>
  镜像并操控 iPhone、iPad、Android 设备以及各类模拟器。<br>
  Claude Code、Codex 和 Cursor 通过 MCP 在同一块屏幕上测试，你可以随时接手操作。<br>
  借助 Tether Fleet，你们的 Mac 就是整个团队共用的自托管设备农场。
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

需要搭载 **Apple 芯片、运行 macOS 26 或更高版本的 Mac**。[下载 Tether](https://github.com/ldakhoa/tether/releases/latest) 并拖到「应用程序」文件夹，或用 Homebrew 安装。

```sh
brew install --cask ldakhoa/tether/tether
```

打开 Tether，在侧边栏选择模拟器或已连接的真机。你可以直接在镜像画面上点击、滑动和输入文字。

如果只用浏览器页面，安装命令行工具即可。它们不需要 Mac 应用，也适合远程 Mac 和 CI 环境。[了解如何在没有 Mac 应用时使用 Tether](docs/standalone.md)

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

## 在 Mac 和浏览器中都很流畅

![Tether 的浏览器页面：中间是打开 Lakeside 的 iPhone Duo 模拟器，左侧是设备列表，右侧是设备设置](App/Screenshots/browser-dark.webp)

无论在 Mac 应用还是浏览器中，Tether 的镜像画面最高都可达每秒 60 帧。打开 `tether serve` 给出的配对链接，就能在页面上点击、拖动、输入文字、录屏和调试。一张画布最多可以放九台设备。

- **响应快。** 在静止的 iPhone 模拟器画面上点击，**28 毫秒**后页面就会显示结果。0.7.0 版本前后需要 44 毫秒。
- **画面稳。** 在 60 Hz 显示器上，Mac 应用现在每 1,200 帧只丢 0.2 帧。0.7.0 及更早版本会丢 21 帧。
- **颜色准。** 在 Chrome 中，浏览器页面显示的 sRGB 和 Display P3 颜色误差不超过 1 级（共 255 级）。Display P3 需要支持该色域的屏幕。

点击耗时为中位数，在模拟器所在的同一台 Mac 上用 Chrome 测得。丢帧数通过回放画面测得，没有连接设备。[查看各项数据的测量方法](docs/benchmarks.md#the-live-mirror)

## Tether Fleet

**把团队的 Mac 变成共享的设备实验室。** Fleet 把所有 Mac 上的 iOS 和 Android 模拟器集中到一个页面。同事在浏览器中就能打开，编程智能体和 CI 任务会分到下一台空闲设备。Fleet 由你自行部署，一台 Mac 就能开始。Fleet 目前为测试版。

[![Fleet 控制台按 Mac 分组显示设备及其空闲或占用状态](https://tethercli.space/fleet/devices-dark.webp)](https://fleet-demo.tethercli.space/)

**[体验 Fleet 演示](https://fleet-demo.tethercli.space/)** · [了解 Fleet](https://tethercli.space/fleet/) · [Fleet 文档](https://tethercli.space/fleet/docs/)

演示使用示例数据，无需登录。

- **没有 Mac 也能评审构建。** 构建只需上传一次，同事就能在浏览器里的模拟器上打开它，并在该构建下留言。
- **让云端智能体用上 iPhone。** 运行在 Linux 上的智能体，可以在你 Mac 的 iOS 模拟器中操作你的应用。
- **测试可以排队。** 匹配的设备都被占用时，CI 任务可以排队等候，有设备空闲就开始。
- **看清测试为何失败。** 每次运行都会列出各个步骤和未通过的检查，还可以保留视频。

[![Lakeside 示例应用的 Fleet 运行报告：点按 Reserve 后应用显示 Booking failed，因此该步骤失败](https://tethercli.space/fleet/runs-dark.webp)](https://fleet-demo.tethercli.space/)

### 按名称借用设备

在一台 Mac 上运行一次 `tether lend`，获得你授权的人就可以借用设备。

```sh
tether borrow "iPhone 17 Pro"
tether return
```

如果没有空闲设备，有余量的 Mac 会新建一台。如果所有 Mac 都已满载，你会进入排队。为你新建的设备在归还后会被删除，`tether lend` 也不会借出你已有的模拟器。

要共享已有的模拟器，运行 `tether join` 并从列表中选择。

`join`、`lend`、`borrow` 和 `return` 将随 0.8.0 之后的第一个版本发布。在此之前，请[从源码构建 Tether](#从源码构建)。[进一步了解借出和借用](docs/fleet-lend-and-borrow.md)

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
- **重复执行测试。** 在 CI 中用 `tether` CLI 构建应用、按标签点击并保存截图。
- **查看远程构建。** 在浏览器中操作云端 Mac 上的设备，无需在本地重新构建应用。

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

- **Apple** — 使用模拟器、构建应用或运行可选的 UI 测试运行器需要 Xcode。请将 iPhone 或 iPad 与 Mac 配对，开启开发者模式，解锁设备，然后在 Tether 中选择 **Set Up Control…**。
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
