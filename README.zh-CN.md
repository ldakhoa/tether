<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="88" height="88" alt="Tether 的应用图标：一只白色山羊从蓝色图纸的边缘探出头来">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  在 Mac 或浏览器中镜像并操控 iOS 和 Android 设备。<br>
  看着编程智能体在同一台设备上测试你的应用，需要时就接手操作。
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
  <a href="https://tethercli.space/media/tether-one-take-1080p.mp4">
    <img src="https://tethercli.space/assets/tether-one-take-finale.webp" width="100%" alt="观看 Tether 演示（1 分 20 秒）"><br>
    <b>▶ 观看 Tether 演示（1 分 20 秒）</b>
  </a>
</p>

<p align="center">
  <a href="https://tethercli.space/#film">观看带字幕的视频</a> ·
  交互演示使用模拟设备和示例应用 Lakeside。
</p>

## 安装

需要搭载 Apple 芯片的 Mac，系统版本为 **macOS 26 或更高版本**。[下载 Tether](https://github.com/ldakhoa/tether/releases/latest) 并拖到「应用程序」文件夹，或用 Homebrew 安装。

```sh
brew install --cask ldakhoa/tether/tether
```

打开 Tether，在侧边栏选择模拟器或已连接的真机。你可以直接在镜像画面上点击、滑动和输入文字。

在远程 Mac 或 CI 环境中，可以[单独运行 CLI、MCP 服务器和浏览器界面](docs/standalone.md)，无需安装 Mac 应用。

## 为什么选择 Tether

让智能体重现结账时的错误。你可以在镜像画面里看到每次点击，在 Agent 标签页查看对应的工具调用。如果应用需要面容 ID 验证，智能体可以暂停，等你登录。

![智能体在 iPhone 模拟器上登录 Lakeside，Tether 在屏幕旁显示每次工具调用](App/Screenshots/agent-sign-in.webp)

- **由你确认重要操作。** 默认情况下，智能体删除模拟器或安装应用前，Tether 会先征求你的同意。
- **在画面上标注。** 给按钮添加批注，把突出显示该元素的截图发给智能体。
- **边操作边调试。** 重现问题时，直接在镜像画面旁查看网络请求、日志和崩溃报告。
- **测试不同布局。** 更改文字大小、折叠 iPhone Duo 模拟器，或在三维视图中检查界面层级。
- **重复执行测试。** 在 CI 中用 `tether` CLI 构建应用、按标签点击并保存截图。
- **查看远程构建。** 在浏览器中操作云端 Mac 上的设备，无需在本地重新构建应用。

<details>
<summary>确认一次点击需要多长时间？</summary>

在 iPhone 17 模拟器上预热后测量 20 次点击，取耗时中位数。每次测量都包含确认应用响应的时间。[查看测试环境、Android 结果和智能体任务耗时](docs/benchmarks.md)。

<picture>
  <source media="(prefers-color-scheme: light)" srcset="Tools/TapTiming/tap-times-zh-CN-light.svg">
  <img src="Tools/TapTiming/tap-times-zh-CN-dark.svg" width="900" alt="Tether MCP 按标识符、元素引用和坐标点击的耗时中位数分别为 162.5、227.9 和 215.9 毫秒。">
</picture>

</details>

## Tether Fleet

通过 Fleet，团队可以共享多台 Mac 上的 iOS 和 Android 模拟器。你可以直接在浏览器中试用新构建的应用，也可以让 Fleet 为编程智能体或 CI 任务分配下一台空闲设备。

[![Fleet 控制台按 Mac 分组显示设备及其空闲或占用状态](https://tethercli.space/fleet/devices.webp)](https://fleet-demo.tethercli.space/)

**[体验 Fleet 演示](https://fleet-demo.tethercli.space/)** · [了解 Fleet](https://tethercli.space/fleet/) · [Fleet 文档](https://tethercli.space/fleet/docs/)

演示使用示例数据，无需登录。要自行部署 Fleet，请先[设置中心服务器](docs/team-simulators.md)，再[接入智能体和 CI](docs/fleet-agents.md)。

## 连接编程智能体

在 `main` 分支中，Tether 的 MCP 服务器提供 150 多种工具。智能体可以读取屏幕、按标签点击、等待视图出现，再检查随后发出的网络请求。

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
| **iPhone / iPad** | 通过 USB 或 Wi-Fi 测试双指手势、检查辅助功能元素，或通过代理捕获网络请求。 |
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

安装 Xcode、[Tuist](https://tuist.dev)、[rustup](https://rustup.rs)、Node.js 22.18 或更高版本和 npm。在仓库根目录下执行以下命令，使用[项目指定的 Rust 工具链](rust-toolchain.toml)。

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
