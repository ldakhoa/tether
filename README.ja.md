<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="128" height="128" alt="Tether のアプリアイコン：青い製図用紙の端から顔をのぞかせる白いヤギ">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  モバイル開発者とコーディングエージェントのためのオールインワン・デバイスアプリ。<br>
  iOS と Android の実機、シミュレータ、エミュレータを Mac やブラウザからミラーリングして操作。<br>
  同じデバイスをコーディングエージェントに渡し、その作業を見守ることもできます。
</p>

<p align="center">
  <a href="https://github.com/ldakhoa/tether/actions/workflows/core.yml"><img src="https://github.com/ldakhoa/tether/actions/workflows/core.yml/badge.svg" alt="Checks of the Rust core"></a>
  <a href="https://github.com/ldakhoa/tether/releases/latest"><img src="https://img.shields.io/github/v/release/ldakhoa/tether" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/ldakhoa/tether" alt="License: GPL-3.0"></a>
</p>

<p align="center">
  <a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · 日本語
</p>

<p align="center">
  <a href="https://github.com/ldakhoa/tether/releases/latest"><b>ダウンロード</b></a> ·
  <a href="https://tethercli.space/">ウェブサイト</a> ·
  <a href="#インストール">インストール</a> ·
  <a href="#機能">機能</a> ·
  <a href="README.md#screenshots">スクリーンショット</a> ·
  <a href="README.md#what-works-where">デバイス別の対応状況</a> ·
  <a href="README.md#connecting-an-agent">エージェントの接続</a> ·
  <a href="README.md#standalone-cli-and-browser-ui-without-the-mac-app">スタンドアロンの CLI とブラウザ</a> ·
  <a href="README.md#guides">ガイド</a> ·
  <a href="README.md#building-from-source">ソースからビルド</a>
</p>

<p align="center">
  <a href="https://tethercli.space/media/tether-one-take-1080p.mp4">
    <img src="https://tethercli.space/assets/tether-one-take-finale.webp" width="100%" alt="Tether のデモを見る（1分20秒）"><br>
    <b>▶ Tether のデモを見る（1分20秒）</b>
  </a>
</p>

<p align="center">
  <a href="https://tethercli.space/#film">字幕付きで見る</a> ·
  <a href="https://tethercli.space/live/?tour=1&amp;theme=dark&amp;appearance=light"><b>ブラウザでツアーを体験</b></a><br>
  ツアーは架空のデバイスで動作します。最新の操作は <a href="https://github.com/ldakhoa/tether/tree/main">main</a> ブランチで試せます。
</p>

<p align="center">
  <b>各10秒の動画</b> ·
  <a href="https://tethercli.space/media/checkout.mp4">予約エラーの調査</a> ·
  <a href="https://tethercli.space/media/fold-gesture.mp4">折りたたみとジェスチャ</a> ·
  <a href="https://tethercli.space/media/simulator-inputs.mp4">シミュレータへの入力</a> ·
  <a href="https://tethercli.space/media/record-replay.mp4">記録と再生</a>
</p>

Tether は無料でオープンソースの、Mac 向けオールインワン・デバイスアプリです。デバイスの画面を Mac のウインドウに
表示し、そのままタッチや文字入力ができます。アプリ開発中によく使うツール（ログ、クラッシュレポート、ネットワーク通信、
Build & Run、アクセシビリティのチェック、ビュー階層）は、隣のインスペクタにまとまっています。同じデバイスを、
Model Context Protocol（MCP）サーバを通じて Claude Code、Codex、Cursor などの AI コーディングエージェントから、
`tether` コマンドを通じてスクリプトや CI からも利用できます。リスクのある操作は、あなたが承認します。

自分の Mac では、Xcode の Device Hub の代わりとして使え、エージェントも同じデバイスを使えます。エージェントがアプリを
ビルドしてテストするクラウド上の Mac では、`tether serve` が Mac アプリなしで動きます。Tailscale か SSH トンネルを
通じて、手元のノートパソコンのブラウザでそのデバイスを開けるので、ブランチを手元に取ってきてビルドし直す必要は
ありません（[スタンドアロンの CLI とブラウザ](README.md#standalone-cli-and-browser-ui-without-the-mac-app)を参照）。
チーム向けには、自前で運用できる [Tether Fleet](#tether-fleet) で 1 台以上の Mac を 1 つのブラウザ URL にまとめ、
ビルドのアップロード、レビュー、ライブセッション、[YAML テストフロー](#yaml-テストフロー)を利用できます。

> Tether はまだ若いプロジェクトです。いちばん充実しているのはシミュレータで、実機と Android エミュレータは
> 対応範囲がまだ狭くなっています（[デバイス別の対応状況](README.md#what-works-where)を参照）。

> このページは概要、インストール、機能一覧だけを翻訳したものです。最新かつ正確な内容は
> [英語版 README](README.md) を参照してください。アプリの表示は現在英語のみのため、メニューやボタンの名前は
> 英語のまま記載しています。

## インストール

1. [最新リリース](https://github.com/ldakhoa/tether/releases/latest)からディスクイメージをダウンロードし、
   Tether を「アプリケーション」フォルダにドラッグします（`brew install --cask ldakhoa/tether/tether`
   でも入れられます）。Apple シリコン搭載 Mac の macOS 26 が必要で、
   以降は自動でアップデートされます。[ソースからビルド](README.md#building-from-source)することもできます。
2. Tether を開き、サイドバーでシミュレータ、エミュレータ、または接続済みのデバイスを選びます。シミュレータには
   Xcode が必要です（[動作環境](README.md#requirements)を参照）。
3. デバイスをコーディングエージェントに渡すには、MCP サーバをオンにし、Settings ▸ Agents で使いたい
   エージェントの横にある Connect を押すか、手動で追加します。

   ```sh
   claude mcp add --scope user tether -- /Applications/Tether.app/Contents/MacOS/tether-mcp
   ```

   その他のエージェントについては[エージェントの接続](README.md#connecting-an-agent)を参照してください。

何もインストールせずに試すには：macOS 26 を搭載した Apple シリコン Mac と Node.js があれば、次のコマンド 1 つ（[npm パッケージ](https://www.npmjs.com/package/@tether-cli/tether)）で
架空のデバイスを備えた Tether のホストが起動し、ブラウザページへのリンクが表示されます。Xcode もシミュレータも
不要です。

```sh
npx @tether-cli/tether serve --demo
```

Mac アプリを使わず、`tether` コマンド、MCP サーバ、ブラウザページだけが必要な場合は、Homebrew で
インストールしてホストを起動します。

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

[Mac アプリを使わないスタンドアロンの CLI とブラウザ UI](README.md#standalone-cli-and-browser-ui-without-the-mac-app)
を参照してください。

## 機能

### コーディングエージェントのために

- **iOS シミュレータ、Android エミュレータ、実機に対応し、150 を超えるツールを備えた MCP サーバ。**
  エージェントは画面をテキストのアクセシビリティツリーとして読み取り（`describe_ui`）、座標を推測するのではなく
  ラベルや識別子でタップし、スリープする代わりに要素の出現を待ちます（`wait_for`）。正確なラベルや識別子はローカルで
  解決され、スタンドアロンの Mac ではオプションの [Jev タップルーター](Core/README.md#tap-routing)（既定はオフ）で、
  iOS シミュレータ上の表示中のボタンを単一の意図（`intent`）から選ぶこともできます。フォームに入力し、複数の
  手順をまとめて実行し、設定またはブラウザのページで許可すれば言葉で書いた目標を自分の小さなモデルに任せ、
  プロジェクトをビルドして実行し、ログとクラッシュレポートを読み、ネットワーク通信を
  キャプチャし、Web ビューと動作中の UIKit ビューを調査し、画像・動画・Mac のカメラ映像をシミュレータのカメラに
  流し、iPhone Duo を折りたたみ、位置情報・言語・デバイス設定を変更します。すべてのツールは
  [ツールリファレンス](Core/crates/tether-cli/skill/tether/reference.md)に載っています。
- **主導権は常にあなたに。** サーバはあなたがオンにするまでオフで、ネットワークではなく Mac 上の Unix
  ソケットで待ち受けます。アプリのインストールや削除、シミュレータの削除、URL を開く、Web ページでの
  スクリプト実行、アプリのファイルへの書き込みなどの操作は、先に確認を求めます。人が必要な場面
  （Face ID、パスコード、サインイン、購入）では、エージェントはデバイスをあなたに渡して待ちます。同じ
  デバイスを使う 2 つのエージェントは順番に操作します。
- **ワンクリックでセットアップ。** Claude Code、Codex、Cursor、VS Code、Antigravity に対応し、その他の
  MCP クライアント向けには貼り付け用のスニペットがあります。エージェントスキルが、Claude Code と Codex に
  ツールの上手な使い方を教えます。
- **エージェントが作った画面をレビュー。** 画面を止めて番号付きのメモを描き込み（各メモはその下の要素に
  吸着します）、マーク付きのスクリーンショットと切り抜きを添えたテキストとしてエージェントに送ります。
  エージェントはレビューを依頼して答えを待ち、直したメモを一つずつ閉じていけます。

<p align="center">
  <img src="App/Screenshots/agent-sign-in.webp" width="900" alt="サンプルの宿泊予約アプリを実行している iPhone シミュレータをミラーリングしている Tether のメインウインドウの録画。エージェントが tether コマンドを通じてサインイン画面をテキストとして読み取り、メールアドレスとパスワードを入力して Sign in をタップし、キャビンの詳細画面が表示されるのを待ちます。各呼び出しはミラーの隣の Agent タブに表示され、ミラー上のバナーにはエージェントの名前が示されます。">
</p>

#### タップして結果を確認するまでの時間

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="Tools/TapTiming/tap-times-ja-light.svg">
    <img src="Tools/TapTiming/tap-times-ja-dark.svg" width="900" alt="確認済みタップ 1 回の所要時間の中央値（テスト別）。ID 指定とラベル確認：Tether MCP (3018d1d3) 162.5 ミリ秒、WebDriverAgent 17.3.2 366.4 ミリ秒（2.3 倍遅い）、Appium 4.1.0 375.4 ミリ秒（2.3 倍遅い）、XcodeBuildMCP 2.7.0 1,758.3 ミリ秒（10.8 倍遅い）。参照指定と画面取得：Tether MCP (3018d1d3) 227.9 ミリ秒、WebDriverAgent 17.3.2 417.8 ミリ秒（1.8 倍遅い）、Appium 4.1.0 418.8 ミリ秒（1.8 倍遅い）、XcodeBuildMCP 2.7.0 1,427.5 ミリ秒（6.3 倍遅い）。座標指定と画面取得：Tether MCP (3018d1d3) 215.9 ミリ秒、WebDriverAgent 17.3.2 427.6 ミリ秒（2.0 倍遅い）、Appium 4.1.0 439.3 ミリ秒（2.0 倍遅い）。">
  </picture>
</p>

各バーは M5 Pro 上の iPhone 17 シミュレータ（iOS 27.0）でウォームアップ後に 20 回タップした
**中央値（ミリ秒）**で、バーの後ろの倍率は同じテストでの Tether との所要時間の比です。アプリが
タップを記録し、応答に新しいラベルが含まれたときに、確認済みのタップとして数えます。ID 指定では
新しいラベルだけを確認し、ほかの 2 項目では画面全体を取得します。WebDriverAgent と Appium は
アイドル待ちとアニメーション待ちをゼロにしました。既定の待機設定では、タップ 1 回に 268〜282
ミリ秒多くかかりました。XcodeBuildMCP は識別子で要素を探せないため、ID 指定の時間には画面の取得が
1 回含まれます。参照指定では 40 ミリ秒押し続ける `touch` を使い、座標を指定したタップはできません。
セッションの開始とモデルの推論は含みません。

Tether のタップは 60 ミリ秒押し続け（スイッチが反応するために必要です）、要素をタップする前に
その位置に何があるかをデバイスに確認します。新しい参照を得るために先に画面を取得すると、タップ
1 回あたり約 80 ミリ秒増えます。Android 15 エミュレータでは、Tether は待機をゼロにした Appium より
遅くなりました。参照を使ったタップから画面取得までは 402.4 ミリ秒で、Appium は 57.5 ミリ秒（既定の
待機では 546.8 ミリ秒）でした。「設定」アプリの画面の取得は 22.9 ミリ秒で、
Appium は 19.5 ミリ秒でした。

6 回のタップをそれぞれ確認し、最後に画面全体を取得しました。各 6 試行の中央値は、Tether の
バッチ 1 回で **1.24 秒**、CLI のストリーミング再生で **1.23 秒**、WebDriverAgent で **2.26 秒**、
Appium で **2.30 秒**、XcodeBuildMCP で **8.54 秒**でした。入れ子のビューや WebKit ではさらに
時間がかかることがあります。[テストの再現方法](Tools/TapTiming/README.md)と、p95 を含むすべての
数値は[ベンチマーク](docs/benchmarks.md#one-confirmed-tap)（英語）をご覧ください。

モデルの思考時間を含め、エージェントがタスク全体を終えるまでの時間は
[エージェントのタスク所要時間](docs/benchmarks.md#agent-task-timings)（英語）にまとめています。3 種類のエージェントについて、
改善の前後、`run_steps` を使った場合、`run_goal` を使った場合を比較し、並べて実行した録画も載せています。

### `tether` コマンド

同じツールを、シェル、スクリプト、CI から使えます。

```sh
tether devices
tether elements --refs                        # @eN の要素参照つきで画面をテキストで取得
tether tap @e2 --settle                       # タップし、UI が落ち着くのを待って差分を表示
tether wait-for "Welcome" --within 20
tether screenshot -o shot.png
tether record start --index                   # フレームと入力のタイムラインを添えて録画
tether logs --level error --last 60
tether network requests --status error        # 記録された HTTP と HTTPS の通信
tether audit --largest-text                   # この画面のアクセシビリティの問題
tether build-run MyApp.xcodeproj --scheme MyApp
tether simulator run -- ./ui-tests.sh         # 1 回のジョブ用の一時的なシミュレータ
tether headless --device-set /tmp/sims        # ウインドウなし。承認はターミナルで行う
```

すべてのツールに専用のコマンドがあり、`tether tools` で一覧を表示できます。終了ステータスで、ツールの失敗、
Tether が起動していない、人が承認を拒否した、承認する人がいない、を区別できるので、スクリプトは再試行せずに
止まれます。`tether tunnel` を使うと、別のマシンから同じツールを利用できます。
[`tether` コマンド](docs/cli.md)には、ほかのコマンド、終了ステータス、ターミナルでの承認の求め方が
載っています。

### YAML テストフロー

- **宣言的なモバイルフロー**：名前付きの操作や要素チェック、承認付きの
  [特定アプリのデータ消去](docs/flows.md#clearing-one-app)を含む [YAML フロー](docs/flows.md)（`tether flow check`、
  `tether flow run`）を記述・実行できます。[既存のモバイル YAML スイートをオフラインでインポート](docs/flows.md#import-a-mobile-yaml-suite)することもできます。
- **記録と検証**：[ブラウザでフローを記録](docs/flows.md#capture-a-flow-in-the-browser)したり、
  [フリートのエージェントの操作を記録](docs/flows.md#capture-a-fleet-agents-steps)して検証の経過をライブで確認し、
  必要に応じて検証済みの YAML を閲覧者と共有できます。
- **フリートでの並列実行**：[フリートで同じビルドを並列テスト](docs/flows.md#run-on-a-fleet)し、フローを複数の
  シミュレータやエミュレータに振り分け、Mac の負荷が高いときは空きができるまで待機できます。iOS・iPadOS 18.5
  以降では、シミュレータで起動するバックグラウンドサービスを実行ごとに選べます（変更するとシミュレータが再起動します）。
- **レポートと動画**：フリートを通じてレポートと閲覧専用のライブ画面を共有したり、
  [音声なしのフロー動画を録画](docs/run-videos.md)して[ステップごとに再生](docs/fleet-runs.md#play-a-flow-video)できます。

### Tether Fleet

- **チーム向けのセルフホストハブ**：`tether-hub`（または `tether hub`、macOS・Linux 対応）を動かすと、
  チームメンバーは 1 つの URL からビルドのアップロード、結果のレビュー、ブラウザでのシミュレータ・エミュレータ操作
  （1 デバイス 1 人、エンドツーエンド暗号化セッション）を行えます。まずは
  [チームでシミュレータを共有する](docs/team-simulators.md)または[フリートの仕組み](docs/fleet.md)を参照してください。
- **ファイアウォール内側の Mac も接続**：Mac は **Settings ▸ Remote** または `tether serve --hub` からハブへ
  発信接続し、負荷と受け入れ上限を報告します。手動テストでは Mac アプリから
  [USB 接続の実機を個別に共有](docs/fleet-macs.md#real-devices)できます。
- **エージェント、CI、使い捨てワーカー**：スコープ付きトークンで
  [フリートのエージェント](docs/fleet-device-control.md#control-a-virtual-device-from-an-agent)に仮想デバイスの操作を許可し、
  [1 回限りの使い捨てワーカー](docs/fleet-disposable-workers.md)を実行したり、
  [レビュー Webhook](docs/review-hooks.md) を送信したりできます。
- **Linux・macOS CI 向け軽量クライアント**：[`tether-fleet` をインストール](docs/fleet-cli.md)すると、Mac ホストを入れずに
  ビルドのアップロード、フローの実行、フリート用 MCP サーバの起動ができます。

### ミラーリングと操作

- デバイスの画面を、本体フレームの中に描いた状態で Mac のウインドウにライブ表示します。
  Kitty グラフィックス対応のターミナルにも、本体フレームとツールバー、デバイス一覧、インスペクタ付きで表示でき、
  クリック、スクロール、文字入力、ズーム、画面収録で操作できます（`tether watch`）。
- クリックでタップ、ドラッグでスワイプ、2 本指でピンチ、Mac のキーボードで文字入力（Capture Keyboard は、
  ショートカットを含むすべてのキーをデバイスに送ります）。Command-C、X、V はデバイス上でコピーとペーストを
  行い、Send Clipboard と Get Clipboard はデバイスと Mac の間でテキストを受け渡します。
- iPhone または iPad シミュレータのミラーの下端から上にドラッグするとホームに戻ります。iPhone Duo の
  内側の画面の下端からも同じです。
- ホーム、ロック、音量、Siri、アプリスイッチャー。Apple Watch シミュレータの Digital Crown と
  サイドボタン。回転。iPhone Duo シミュレータと折りたたみ式 Android デバイスの折りたたみと展開。
  Android エミュレータの指紋センサーへのタッチ（画面ロックと指紋の登録が必要）。画面だけのコンパクト
  ウインドウ。
- ミラーをその場で拡大縮小、ウインドウに合わせる、実寸で表示。ミラーがキャンバスからはみ出すときは、
  Option–Command を押しながらドラッグして移動します。
- デバイスキャンバス（Mac アプリとブラウザページの両方）：複数のデバイスを 1 つの面に並べ、それぞれをライブで表示してその場で操作できます。
  実際の大きさの比率で 1 列に並べ、移動、サイズ変更、まとめての拡大縮小ができます。
- スクリーンショットと画面収録（MPEG-4 または QuickTime）。本体フレームの有無を選べます。

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="App/Screenshots/canvas-light.png">
    <img src="App/Screenshots/canvas-dark.png" width="900" alt="Tether のデバイスキャンバス：Apple Watch、iPad、iPhone、Android スマートフォンが実際の大きさの比率で並び、それぞれにサンプルの宿泊予約アプリが表示されています。Apple Watch が選択され、インスペクタにその詳細が表示されています。">
  </picture>
</p>

### iPhone Duo

- iPhone Duo シミュレータは、ミラーの下のバーから折りたたみ・展開できます。Closed、Partially Open、Open の
  ほか、スライダで任意のヒンジ角度にできます。
- Xcode が持つデバイスモデルで描かれ、Device Hub と同じように折りたたみ、展開し、画面を切り替えます。
  ミラーには点灯しているほうの画面が表示され、クリック、タッチ、テキストとしての画面もそれに追従します。
- エージェントやスクリプトからも折りたためます（`tether fold half-open`、またはヒンジ角度を度で指定）。
  折りたたみには Xcode 27 以降が必要です。

<p align="center">
  <img src="App/Screenshots/duo-fold.webp" width="900" alt="サンプルの宿泊予約アプリを表示した iPhone Duo を選択した Tether のメインウインドウ：Duo がカバー画面から内側の画面へ向きを横に変えながら開き、再び閉じる様子">
</p>

### すべてのデバイスを 1 つのリストに

- 実機の iPhone、iPad、Android デバイス（USB とワイヤレスデバッグ）、iOS・iPadOS・watchOS シミュレータ、
  Android エミュレータ（スマートフォン、タブレット、ブック型とフリップ型の折りたたみ端末）を 1 つの
  サイドバーに表示します。並べ替え、フィルタ、折りたためるセクションに対応しています。
- Xcode や Android Studio を開かずに、シミュレータと Android エミュレータを作成、名前変更、起動、終了、
  削除できます。エミュレータは編集、複製、データ消去、コールドブートもでき、起動中ならスナップショットの
  保存と読み込みもできます。共有キャッシュのないシミュレータランタイムには印が付き、Tether がそのキャッシュを
  作成できます。エージェントは削除、データ消去、キャッシュ作成の前に確認が必要です。
- 使えないデバイスには、その理由と対処方法が表示されます（未ペアリング、デベロッパモードがオフ、
  USB デバッグが未承認、再起動後にロックされたまま、接続圏外）。

### ミラーの隣のインスペクタ

| タブ | できること |
| --- | --- |
| Info | モデル、OS、接続方法、識別子、ミラーの動作状況（エンジン、解像度、フレームレート）。 |
| Device Settings | 外観モード、Liquid Glass、文字サイズ、アクセシビリティのオプション（視差効果を減らす、アニメーションを遅くする、高コントラスト、カラーフィルタ）、音量、位置情報のシミュレーションと経路の再生、言語と地域。Android エミュレータではバッテリー、ネットワーク速度、モバイル通信、着信と SMS、スナップショットも。 |
| Apps | **Add Apps…** を選ぶか、ビルドをミラーか Apps タブにドロップしてインストール。Apple デバイスには選択中のデバイス向けの `.app` か `.ipa`、Android には `.apk` を使います。起動、終了、アンインストール、アプリのデータのダウンロード。 |
| Reports | プロセスとレベルで絞り込めるシステムログ（一時停止と追従に対応）。クラッシュレポートは例外とクラッシュしたスレッドに要約。 |
| Network | 2 つのソースを持つネットワークインスペクタ。Proxy は HTTP と HTTPS のヘッダとボディを取得し、HAR と cURL を書き出し、通信を遅くしたり失敗させたりできます。App Metrics は、[オプトインした](Packages/TetherNetworkMetrics/README.md) iOS シミュレータ上の Debug アプリから URLSession の概要をライブ表示します。 |
| Build & Run | Xcode または Android の Gradle プロジェクトをデバイス向けにビルドして実行。ビルド履歴つき：回数、所要時間の中央値、クリーンとインクリメンタルの比較、失敗。 |
| App Actions | プッシュ通知の送信（iOS シミュレータ）、実行時の権限の付与と取り消し、ステータスバーの上書き、キーチェーンのリセット（iOS シミュレータ）。 |
| Accessibility | ラベルの欠落、小さいタッチターゲット、低いテキストコントラスト、ラベルのない画像、重複ラベルを最大の文字サイズでも検査。VoiceOver の読み上げ順に画面をたどり、各要素を囲んで表示し、タップして読み上げます。 |
| Agent | MCP サーバのスイッチ、接続中のエージェント、このデバイスでの操作内容。 |
| Review | 画面を止めてエージェント向けに描き込んだメモ（Device ▸ Review Screen、⇧⌘A）と、未解決のメモが残っている保存済みレビュー。 |

### ビューと Web ページの調査

- **View Inspector**（Device ▸ Inspect Views…）：最前面のアプリのビュー階層をレイヤーごとに分解し、遠近感の
  ある 3D かフラットな 2D で表示します。アウトライン、検索できるプロパティインスペクタ、ビュー間の距離測定
  つきです。iPhone と iPad のシミュレータでは、Tether が調査用に再起動したアプリであれば、アプリに SDK を
  組み込まなくても実際のビューを表示します。UIKit のビューとその Auto Layout 制約、SwiftUI 画面の
  ホスティングビューと描画レイヤーです。その他のアプリやデバイスは、アクセシビリティ要素を表示します。
- **Web Inspector**（Device ▸ Inspect Web Views…）：iPhone または iPad シミュレータの Safari のページと
  調査可能な Web ビューを一覧表示し、そのどれに対しても Safari の Web Inspector を Tether のウインドウで
  開きます。要素ピッカーはミラー上で使えます。

アプリやデバイスの種類ごとに何が表示されるかは、[ビューと Web ページの調査](docs/inspecting.md)を参照して
ください。

### ブラウザから、または iPhone から

- **インストール不要のブラウザページ**：Settings ▸ Remote ▸ Open in Browser で、Mac のデバイスを 1 台ずつ、
  またはライブグリッドでミラーリングして操作するページが開きます。シミュレータとエミュレータの作成と管理が
  でき、ミラーの隣にはデバッグツール（アプリ、レポート、ネットワークキャプチャ、デバイス設定、
  アクセシビリティ検査、Web ビュー、View Inspector、エージェントの操作状況）があります。Mac 側で
  有効にすれば、シミュレータやエミュレータの音も再生できます。コードで
  ペアリングし、ローカルネットワーク、SSH フォワード、トンネル経由で別のマシンからも開けます。
- **コンパニオンの iPhone・iPad アプリ**（[`iOS/`](iOS) にあります）：Mac のデバイスをネットワーク越しに
  ミラーリングして操作します。ペアリングはコード、QR コード、リンクで行え、Mac なしでデモを試すこともできます。

ページでできることと接続方法のすべては、[リモート操作](docs/remote.md)を参照してください。

### そのほか

- **テーマ**：29 種類の内蔵カラーテーマに加え、自作のテーマも使えます。JSON ファイルとして読み込み・
  書き出しができます。ブラウザページでも同じ内蔵テーマを使えます。
- **診断情報の書き出し**：バグ報告用です。名前、パス、デバイス識別子は取り除かれます。
- アナリティクスもアカウントもありません。Tether が自分から通信するサーバは、アップデート確認のための
  GitHub だけです。

## そのほかの内容

次の内容は英語版 README をご覧ください。

- [スクリーンショット](README.md#screenshots)
- [デバイス別の対応状況](README.md#what-works-where)
- [動作環境](README.md#requirements)
- [エージェントの接続](README.md#connecting-an-agent)
- [スタンドアロンの CLI とブラウザ UI](README.md#standalone-cli-and-browser-ui-without-the-mac-app)
- [ガイド](README.md#guides)
- [ソースからのビルド](README.md#building-from-source)
- [ライセンス](README.md#license)

`docs/` 以下のガイドは英語です。

Tether は [GNU General Public License バージョン 3](LICENSE) のもとで公開されているフリーソフトウェアです。

Tether が役に立ったら、[GitHub でスター](https://github.com/ldakhoa/tether)を付けていただけると、
ほかの人にも見つけてもらいやすくなります。
