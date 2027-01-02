<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="88" height="88" alt="Tether のアプリアイコン：青い製図用紙の端から顔をのぞかせる白いヤギ">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  <b>Tether for Mac</b> は iOS と Android の画面をミラーリングします。自分で操作することも、MCP 経由でコーディングエージェントに任せることもできます。<br>
  <a href="#tether-fleet"><b>Tether Fleet</b></a> なら、Mac 1 台でチーム全員が使える iOS と Android のテスト環境を構築できます。
</p>

<p align="center">
  <a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · 日本語
</p>

<p align="center">
  <a href="https://github.com/ldakhoa/tether/releases/latest"><b>ダウンロード</b></a> ·
  <a href="https://tethercli.space/live/?tour=1&amp;theme=dark&amp;appearance=light"><b>ブラウザでツアーを体験</b></a> ·
  <a href="#tether-fleet">Tether Fleet</a> ·
  <a href="https://tethercli.space/">tethercli.space</a>
</p>

<p align="center">
  <a href="https://tethercli.space/?play=1#film">
    <img src="https://tethercli.space/assets/tether-one-take-finale.webp" width="100%" alt="Tether のデモを見る（1分20秒）"><br>
    <b>▶ Tether のデモを見る（1分20秒）</b>
  </a>
</p>

<p align="center">
  ツアーではデモ用のデバイスとサンプルアプリ Lakeside を使います。
</p>

## インストール

Fleet に招待された方は、インストールせずに[ブラウザから参加](docs/team-simulators.md#join-your-team)できます。

**Mac がない場合は、** クラウドの Codex や Claude Code に、SwiftUI のアプリやゲームを作って Tether で開くよう頼めます。ブラウザで動くので、Mac、接続したデバイス、ダウンロード、Fleet は不要です。[Tether Preview について](#tether-preview) · [エージェント向けの手順](Tools/tether-preview/swiftui/README.md#from-a-cloud-session)

Tether for Mac には **macOS 26 以降を搭載した Apple シリコン Mac** が必要です。[Tether をダウンロード](https://github.com/ldakhoa/tether/releases/latest)して「アプリケーション」にドラッグするか、Homebrew でインストールします。

```sh
brew install --cask ldakhoa/tether/tether
```

Tether を開き、サイドバーでシミュレータ、エミュレータ、または接続した実機を選びます。ミラー画面で直接クリック、スワイプ、文字入力ができます。

ブラウザ版だけを使う場合は、コマンドラインツールをインストールします。Mac アプリは不要なので、リモートの Mac や CI にも向いています。[Mac アプリなしで Tether を使う方法](docs/standalone.md)。初期段階のビルドは [Linux でも](docs/standalone.md#on-linux) 専用の Android エミュレータと iOS シミュレータを操作できます。

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

## Mac でもブラウザでもなめらか

Mac アプリでもブラウザでも、最大 **60 fps** でデバイスの画面を映します。[キャンバス](docs/remote.md#the-canvas)に最大 9 台のデバイスを並べて、同じアプリを同時にテストできます。

<picture>
  <source media="(max-width: 680px) and (prefers-color-scheme: light)" srcset="App/Screenshots/browser-canvas-compact-light.webp">
  <source media="(max-width: 680px)" srcset="App/Screenshots/browser-canvas-compact-dark.webp">
  <source media="(prefers-color-scheme: light)" srcset="App/Screenshots/browser-canvas-light.webp">
  <img src="App/Screenshots/browser-canvas-dark.webp" width="100%" alt="iPhone 17、Pixel 9（Android）、iPad、Apple Watch、iPhone Duo に表示した Lakeside。左にデバイス一覧、右のインスペクタに iPhone Duo の折りたたみ操作が表示されています。">
</picture>

[デモ端末 4 台](docs/benchmarks.md#in-the-app)をキャンバスに並べたテストでは、Mac アプリは表示用に毎秒 **60 フレーム** を macOS に渡しました。 [iPhone シミュレータ 1 台を使った別のテスト](docs/benchmarks.md#the-browser-page)では、タップの結果が同じ Mac 上の Chrome に表示されるまでの時間は中央値で **28 ms** でした。

## Tether Preview

**Mac がなくても、ブラウザで SwiftUI アプリを作って使えます。**

Tether は Swift のソースを WebAssembly にコンパイルし、ブラウザのタブに表示した iPhone、iPad、iPhone Duo でアプリを開きます。ホットリロードにより、変更は実行中のアプリに読み込まれます。ほとんどの変更では、表示中の画面と状態がそのまま残ります。

![Tether Preview の iPhone で動く Lakeside。ソースの変更により、ボタンの色が変わり、宿泊数を選ぶ操作が加わり、ボタンに宿泊数が表示されます。選んだ 5 泊はそのまま残ります。](App/Screenshots/preview-hot-reload.webp)

アプリの実行中にソースの変更を 3 回保存しました。実際の速度で録画しています。

- **Claude Code のウェブ版：** [プラグインを一度追加](Tools/tether-preview/claude-plugin/README.md#set-up-once)し、“Preview my app in Tether on iPhone Duo.” と頼みます。
- **Codex Cloud：** ホットリロードを使うには、[Tether のコンパイラをセットアップ](Tools/tether-preview/swiftui/README.md#set-up-once)し、`--browser` を付けて [`build.py watch`](Tools/tether-preview/swiftui/README.md#see-each-edit-in-the-running-app) を実行するよう Codex に頼みます。[Tether Preview プラグイン](Tools/tether-preview/README.md#with-the-tether-preview-plugin)でもアプリを開けますが、Codex のコンパイラを使うため、変更のたびにビルドし直す必要があります。
- **手元の Linux：** [コンパイラをセットアップ](Tools/tether-preview/swiftui/README.md#set-up-once)し、[ソースの変更を監視](Tools/tether-preview/swiftui/README.md#see-each-edit-in-the-running-app)します。

アプリの描画には Apple の SwiftUI ではなく独立した実装を使い、対応する API は一部です。アプリが使う Swift パッケージも一緒にコンパイルしますが、バイナリやマクロだけのパッケージには対応していません。公開する前にシミュレータで確認してください。[すべての制限](Tools/tether-preview/swiftui/README.md#limits)

## Tether Fleet

**Mac 1 台から、チームで使えるテスト環境を。**

1 台の Mac で Fleet と iOS シミュレータ、Android エミュレータを動かします。招待されたメンバーは、Windows や Linux でもブラウザからデバイスを選んでアプリをテストできます。

**[Fleet をセットアップ](docs/team-simulators.md#set-up-a-fleet)** · [サンプルビルドを試す](https://tethercli.space/fleet/#testing)（ログイン不要）

<a href="https://tethercli.space/fleet/#how-it-works">
  <picture>
    <source media="(max-width: 680px) and (prefers-color-scheme: light)" srcset="App/Screenshots/fleet-host-compact-light.webp">
    <source media="(max-width: 680px)" srcset="App/Screenshots/fleet-host-compact-dark.webp">
    <source media="(prefers-color-scheme: light)" srcset="App/Screenshots/fleet-host-light.webp">
    <img src="App/Screenshots/fleet-host-dark.webp" width="100%" alt="1 台の Mac で Fleet をホスト。Windows のブラウザから iOS シミュレータ、Linux のブラウザから Android エミュレータを同じアドレスで操作できます。">
  </picture>
</a>

[Mac を追加](docs/fleet-macs.md#adding-macs)すると、同時に使えるデバイスが増えます。チームが開くアドレスは変わりません。

[Device Router](https://tethercli.space/fleet/#how-it-works) が[コーディングエージェント](docs/fleet-agents.md)や [CI ジョブ](docs/flows.md#run-on-a-fleet)のために空いているデバイスを探します。どの Mac もリクエストを処理できない場合は順番を待ちます。

[Tether Fleet](https://tethercli.space/fleet/) はセルフホスト型のオープンソースソフトウェアで、現在はベータ版です。 [セキュリティガイド](docs/fleet-security.md)

<details>
<summary>チームでビルドをレビューするには</summary>

メンバーと[ビルドを共有](docs/fleet-pilot.md)すると、ブラウザからアプリを試してビルドにコメントを残し、そのリンクを送ってもらえます。

<p align="center">
  <a href="https://tethercli.space/fleet/#review-ios"><img src="App/Screenshots/fleet-review.png" width="600" alt="iPhone シミュレータと、このビルドに対するレビュー担当者のコメント。"></a>
</p>

[ローカルで 30 回計測](docs/fleet-benchmarks.md)し、毎回リンク先に正しいコメントが表示されました。表示までの時間は中央値で **103 ミリ秒** でした。2 つのブラウザアカウントと Fleet ハブは同じ Mac（M5 Pro、メモリ 24 GB）で動かしました。

</details>

### 名前を指定してデバイスを借りる

Mac で `tether lend` を実行すると、一時的なデバイスを貸し出せます。既存のシミュレータを貸し出すには、`tether join` で対象を選び、**Agents can control them** をオンにします。初期設定ではオフです。[別のコンピュータから借りる](docs/fleet-lend-and-borrow.md#borrow-a-device)には、デバイス制御用のトークンも必要です。

```sh
tether borrow "iPhone 17 Pro"
tether return
```

[Device Router](https://tethercli.space/fleet/#how-it-works) はまず、指定した機種で空いているものを探します。空きがなければ、一時デバイスの作成を許可した Mac に CPU とメモリの余裕がある場合に限り、新しく作成します。作成できない場合は順番を待ちます。一時デバイスは返却時に削除されます。

`join`、`lend`、`borrow`、`return` を使うには Tether 0.9.0 以降が必要です。[貸し出しと借用について詳しく](docs/fleet-lend-and-borrow.md)

Fleet では通常、Mac で iOS シミュレータを実行します。別途ランチャーを用意すると、エージェントは[使い切りの iPhone ワーカー（実験的機能）](docs/fleet-disposable-workers.md#experimental-single-use-iphone-worker)も利用できます。Android エミュレータは [Linux マシン](docs/fleet-disposable-workers.md#workers-on-a-linux-machine)でも動きます。セルフホストするには、[ハブをセットアップ](docs/team-simulators.md)して[エージェントと CI を接続](docs/fleet-agents.md)します。

## スリムシミュレータ

シミュレータでは、アプリが使わないかもしれないバックグラウンドサービスが数多く動いています。Tether は iOS 18.5 以降の iPhone と iPad のシミュレータを、必須ではないサービスを省いて起動します。1 台あたりのメモリ使用量は 40% 近く減ります。24 GB の Mac で測ったところ、同時に動かせる台数は 2 倍になりました。

<picture>
  <source media="(prefers-color-scheme: light)" srcset="Tools/SimulatorCapacity/slim-ja-light.svg">
  <img src="Tools/SimulatorCapacity/slim-ja-dark.svg" width="900" alt="macOS がメモリ不足を警告するまでに動いた iPhone 17 シミュレータ。iOS 26.3：フル 2 台、スリム 4 台。iOS 27.0：フル 1 台、スリム 2 台。">
</picture>

24 GB の Mac で各 1 回測定。色付きのブロック 1 つがシミュレータ 1 台で、幅は増えたメモリの中央値です。

プッシュ通知、StoreKit、ウィジェット、共有シート、音声入力、UI テストはそのまま使えます。Siri、iCloud、HealthKit、HomeKit のほか、Apple Account でのサインイン、Spotlight、WeatherKit、通話、Apple Watch との連携などもオフになります。アプリに必要な機能が動かない場合は、Info タブで **Restart as Full Simulator** を選びます。Tether はその選択をシミュレータごとに記憶します。

スリムは初期設定でオンです。**Settings ▸ Simulators** でオフにできます。[測定条件とメモリの数値を見る](docs/benchmarks.md#slim-simulators)

## コーディングエージェントのために

決済時の不具合の再現をエージェントに頼んでみましょう。ミラー画面でタップを追いながら、Agent タブでツールの呼び出しを確認できます。Face ID が必要になったら、エージェントは操作を止めてログインを待てます。

![エージェントが iPhone シミュレータで Lakeside にログインし、画面の横に各ツールの呼び出しが表示される様子](App/Screenshots/agent-sign-in.webp)

- **重要な操作を承認する。** 初期設定では、エージェントがシミュレータを削除したりアプリをインストールしたりする前に、Tether が確認を求めます。
- **画面に注釈を付ける。** ボタンにメモを添え、該当箇所を強調したスクリーンショットをエージェントに送れます。
- **画面の横でデバッグする。** 問題を再現しながら、通信内容やログ、クラッシュレポートを確認できます。
- **レイアウトを試す。** 文字サイズを変えたり、iPhone Duo シミュレータを折りたたんだり、ビューを 3D で調べたりできます。
- **複数のデバイスを同時に操作する。** iOS と Android でのログインを頼むと、エージェントが両方で同時に実行します。
- **テストを繰り返す。** CI で `tether` CLI を使ってアプリをビルドし、ラベルを指定してタップし、スクリーンショットを保存できます。
- **リモートビルドを確認する。** 手元でビルドし直さずに、ブラウザからクラウド Mac のデバイスを操作できます。
- **Mac なしで SwiftUI をプレビューする。** クラウドの Claude Code や Codex に頼んで、アプリを [Tether Preview](#tether-preview) で開けます。ブラウザでタップ、入力、折りたたみを試せます。Claude Code のほか、Codex Cloud や Linux で Tether のコンパイラを使う場合は、ホットリロードで変更が実行中のアプリに読み込まれます。[Previews タブ](Tools/tether-preview/swiftui/README.md#open-one-screen-from-its-preview)からは、どの `#Preview` も直接開け、1 つの画面を各ディスプレイ、ダークモード、大きな文字、別の言語でまとめて確認できます。画面上のビューを選ぶと、[それを作ったコードの行](Tools/tether-preview/swiftui/README.md#find-the-code-of-a-view)がわかります。スマートフォンで画面に印を付けて、[メモを Claude に送る](Tools/tether-preview/swiftui/README.md#send-notes-from-a-shared-page)こともできます。GitHub では、アクションが[変更前と変更後の画像を各プルリクエスト](docs/preview-pull-requests.md)に表示します。

<details open>
<summary>タップの結果を確認するまでの時間</summary>

iPhone 17 シミュレータでウォームアップ後に 20 回測定した中央値です。アプリの応答を確認する時間も含みます。[測定条件、Android の結果、エージェントの処理時間を見る](docs/benchmarks.md)。

<picture>
  <source media="(prefers-color-scheme: light)" srcset="Tools/TapTiming/tap-times-ja-light.svg">
  <img src="Tools/TapTiming/tap-times-ja-dark.svg" width="900" alt="Tether MCP のタップ時間の中央値は識別子指定で 162.5 ms、要素参照で 227.9 ms、座標指定で 215.9 ms。">
</picture>

</details>

## エージェントの接続

Tether の MCP サーバーは 150 種類以上のツールを提供します。エージェントは画面を読み取り、ラベルを指定してタップし、ビューの表示を待ってから通信内容を確認できます。

1. **Settings ▸ Agents** で **Enable MCP Server** をオンにします。
2. Claude Code、Codex、Cursor など、使いたいクライアントの横にある **Connect** をクリックします。
3. シミュレータでアプリを開き、エージェントに次のように頼んでみてください。

> Tether でこのシミュレータの画面を読み取り、どんなボタンがあるか教えてください。スクリーンショットも撮ってください。まだ何もタップしないでください。

<details>
<summary>MCP の手動設定</summary>

サーバーを有効にしてから、使うクライアントのコマンドを実行します。

```sh
claude mcp add --scope user tether -- /Applications/Tether.app/Contents/MacOS/tether-mcp
codex mcp add tether -- /Applications/Tether.app/Contents/MacOS/tether-mcp
```

ほかの MCP クライアントでは、設定に次の項目を追加します。

```json
{
  "mcpServers": {
    "tether": { "command": "/Applications/Tether.app/Contents/MacOS/tether-mcp", "args": [] }
  }
}
```

</details>

エージェントがシミュレータで初めて文字を入力すると、Tether はそのシミュレータのパスワードとパスキーの自動入力をオフにします。「設定 ▸ 一般 ▸ 自動入力とパスワード」で再びオンにできます。

## デバイス別の対応状況

どのデバイスでも画面のミラーリング、スクリーンショットの撮影、Xcode や Gradle でのビルドと実行、クラッシュレポートの確認ができます。

| デバイス | 活用例 |
| --- | --- |
| **iOS シミュレータ** | Face ID の失敗を再現したり、プッシュ通知を送ったり、動画をカメラ入力に使ったり、Web ビューを調べたりできます。 |
| **iPhone / iPad** | USB または Wi-Fi 経由での 2 本指ジェスチャのテスト、アクセシビリティ要素の確認、プロキシ経由の通信キャプチャができます。 Mac に保存したパスコード（Touch ID あり・なし）で、Mac、ブラウザ、コマンドラインからロックを解除できます。 |
| **Android エミュレータ** | 決済前にスナップショットを保存し、低速回線や着信を再現した後、元の状態に戻して再テストできます。 |
| **Android 実機** | アプリの権限変更、リアルタイムのログ確認、デバッグ可能なアプリのファイル閲覧、折りたたみ端末の画面切り替えの確認ができます。 |

[全機能の比較表とセットアップ要件、制限事項を見る](docs/devices.md)

<details>
<summary>Apple・Android デバイスの設定</summary>

- **Apple** — シミュレータ、ビルド、オプションの UI テストランナーには Xcode が必要です。iPhone や iPad は Mac とペアリングし、デベロッパモードを有効にしてロックを解除し、Mac アプリまたは[スタンドアロン版のブラウザページ](docs/standalone.md#real-iphones-and-ipads)で **Set Up Control…** を選びます。
- **Android** — Android SDK Platform-Tools をインストールします。実機では USB デバッグを許可し、エミュレータを使う場合はエミュレータとシステムイメージをインストールします。

リアルタイムのログは iOS シミュレータと Android で確認できます。iPhone と iPad の実機ではまだ利用できません。

</details>

## ガイド（英語）

- [ガイド一覧](docs/README.md) · [YAML テストフロー](docs/flows.md) · [Fleet CLI](docs/fleet-cli.md)
- [エージェントスキル](Core/crates/tether-cli/skill/tether) · [MCP ツールリファレンス](Core/crates/tether-cli/skill/tether/reference.md)
- [CLI とスクリプト](docs/cli.md) · [スタンドアロン CLI とブラウザ UI](docs/standalone.md)
- [ビューと Web ページの検査](docs/inspecting.md) · [URLSession メトリクス](Packages/TetherNetworkMetrics/README.md)
- [ブラウザや iPhone からのリモート操作](docs/remote.md) · [アーキテクチャ](docs/architecture.md)
- [スクリーンショット](App/Screenshots) · [開発への参加](CONTRIBUTING.md)

## ソースからビルド

Xcode、[Tuist](https://tuist.dev)、[rustup](https://rustup.rs)、Node.js 22.18 以降、[pnpm](https://pnpm.io/installation) をインストールします。リポジトリのルートで次のコマンドを実行すると、[指定の Rust ツールチェーン](rust-toolchain.toml) が使われます。

```sh
rustup toolchain install --no-self-update
rustup target add aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim wasm32-unknown-unknown
make setup
make run
```

ブラウザ版のビルドに対応する `wasm-bindgen-cli` が必要な場合は、スクリプトの出力にインストールコマンドが表示されます。Mac アプリを含めずに CLI とブラウザ版をビルドするには `make standalone` を実行します。

## ライセンスと謝辞

Tether は [GPL-3.0](LICENSE) のもとで公開されている無料のオープンソースソフトウェアです。

シミュレータの入力処理には [idb](https://github.com/facebook/idb) ([MIT](Packages/TetherSimulator/NOTICE)) の手法を応用しています。

以下のプロジェクトにも感謝します。
[Sparkle](https://sparkle-project.org) · [UniFFI](https://github.com/mozilla/uniffi-rs) ·
[rmcp](https://github.com/modelcontextprotocol/rust-sdk) · [LookinServer](https://github.com/QMUI/LookinServer)
