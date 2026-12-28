<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="88" height="88" alt="Tether のアプリアイコン：青い製図用紙の端から顔をのぞかせる白いヤギ">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  Mac とブラウザで使える、オールインワンのデバイスアプリ。<br>
  iPhone、iPad、Android 実機、シミュレータ、エミュレータの画面を映して操作できます。<br>
  Claude Code、Codex、Cursor も MCP 経由で同じ画面でテストし、いつでも操作を引き継げます。<br>
  Tether Fleet を使えば、手元の Mac がチーム全員で使えるセルフホストのデバイスファームになります。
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

**macOS 26 以降を搭載した Apple シリコン Mac** が必要です。[Tether をダウンロード](https://github.com/ldakhoa/tether/releases/latest)して「アプリケーション」にドラッグするか、Homebrew でインストールします。

```sh
brew install --cask ldakhoa/tether/tether
```

Tether を開き、サイドバーでシミュレータ、エミュレータ、または接続した実機を選びます。ミラー画面で直接クリック、スワイプ、文字入力ができます。

ブラウザ版だけを使う場合は、コマンドラインツールをインストールします。Mac アプリは不要なので、リモートの Mac や CI にも向いています。[Mac アプリなしで Tether を使う方法](docs/standalone.md)

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

## Mac でもブラウザでもなめらか

![Tether のブラウザ画面。中央に Lakeside を開いた iPhone Duo シミュレータ、左にデバイス一覧、右にデバイスの設定が並ぶ](App/Screenshots/browser-dark.webp)

Mac アプリでもブラウザでも、最大 60 fps で画面を映します。`tether serve` が表示するペアリング用リンクを開けば、ページ上でタップ、ドラッグ、文字入力、録画、デバッグができます。1 つのキャンバスに最大 9 台のデバイスを並べられます。

- **すばやい応答。** 静止した iPhone シミュレータの画面をタップすると、**28 ms** でページに結果が表示されます。バージョン 0.7.0 の頃は 44 ms でした。
- **安定した動き。** 60 Hz のディスプレイで Mac アプリが落とすフレームは、1,200 フレームあたり 0.2 です。バージョン 0.7.0 までは 21 でした。
- **正確な色。** Chrome で表示した sRGB と Display P3 の色の誤差は、255 段階のうち 1 段階以内です。Display P3 の表示には対応ディスプレイが必要です。

タップの時間は、シミュレータと同じ Mac の Chrome で測った中央値です。フレーム数は、デバイスを接続せずにフレームを再生して測りました。[各数値の測定方法を見る](docs/benchmarks.md#the-live-mirror)

## Tether Fleet

**チームの Mac を共有のデバイスラボに。** Fleet は、すべての Mac にあるシミュレータとエミュレータを 1 つのページにまとめます。チームメンバーはブラウザで開けます。コーディングエージェントや CI ジョブには、次に空いたデバイスが割り当てられます。セルフホスト型で、Mac 1 台から始められます。Fleet は現在ベータ版です。

[![Mac ごとにデバイスの空き状況を表示する Fleet ダッシュボード](https://tethercli.space/fleet/devices-dark.webp)](https://fleet-demo.tethercli.space/)

**[Fleet のデモを試す](https://fleet-demo.tethercli.space/)** · [Fleet の仕組み](https://tethercli.space/fleet/) · [Fleet ドキュメント](https://tethercli.space/fleet/docs/)

デモはサンプルデータを使用し、ログイン不要です。

- **Mac がなくてもビルドをレビュー。** 一度アップロードすれば、チームメンバーがブラウザ上のシミュレータで開き、ビルドにコメントを残せます。
- **クラウドのエージェントに iPhone を。** Linux 上のエージェントが、あなたの Mac で動く iOS シミュレータでアプリを操作できます。
- **テストは順番待ちできます。** 条件に合うデバイスがすべて使用中なら、CI ジョブは列に並び、空きしだい始まります。
- **テストが失敗した理由がわかる。** 実行ごとに各手順と失敗したチェックを確認でき、動画も残せます。

[![サンプルアプリ Lakeside の Fleet 実行レポート。Reserve をタップすると Booking failed と表示され、手順が失敗した](https://tethercli.space/fleet/runs-dark.webp)](https://fleet-demo.tethercli.space/)

### 名前を指定してデバイスを借りる

Mac で `tether lend` を一度実行すると、アクセスを許可した人がデバイスを借りられます。

```sh
tether borrow "iPhone 17 Pro"
tether return
```

空きがなければ、余裕のある Mac が新しく作ります。どの Mac もいっぱいなら順番待ちになります。新しく作られたデバイスは返却すると削除されます。`tether lend` が手持ちのシミュレータを貸し出すことはありません。

すでにあるシミュレータを共有するには、`tether join` を実行して一覧から選びます。

`join`、`lend`、`borrow`、`return` は 0.8.0 の次のリリースから使えます。それまでは [Tether をソースからビルド](#ソースからビルド)してください。[貸し出しと借用について詳しく](docs/fleet-lend-and-borrow.md)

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
- **テストを繰り返す。** CI で `tether` CLI を使ってアプリをビルドし、ラベルを指定してタップし、スクリーンショットを保存できます。
- **リモートビルドを確認する。** 手元でビルドし直さずに、ブラウザからクラウド Mac のデバイスを操作できます。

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

- **Apple** — シミュレータ、ビルド、オプションの UI テストランナーには Xcode が必要です。iPhone や iPad は Mac とペアリングし、デベロッパモードを有効にしてロックを解除し、Tether で **Set Up Control…** を選びます。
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
