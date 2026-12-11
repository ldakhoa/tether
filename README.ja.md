<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="128" height="128" alt="Tether のアプリアイコン：コーラル色のケーブルにつながったミント色のスマートフォン">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  iPhone、iPad、シミュレータ、Android エミュレータを Mac にミラーリングして操作。<br>
  同じデバイスをコーディングエージェントに渡し、その作業を見守ることもできます。
</p>

<p align="center">
  <a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · 日本語
</p>

<p align="center">
  <a href="https://github.com/ldakhoa/tether/releases/latest"><b>ダウンロード</b></a> ·
  <a href="https://khoale.space/apps/tether/">ウェブサイト</a> ·
  <a href="#インストール">インストール</a> ·
  <a href="#機能">機能</a> ·
  <a href="README.md#screenshots">スクリーンショット</a> ·
  <a href="README.md#what-works-where">デバイス別の対応状況</a> ·
  <a href="README.md#connecting-an-agent">エージェントの接続</a> ·
  <a href="README.md#building-from-source">ソースからビルド</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="App/Screenshots/main-light.png">
    <img src="App/Screenshots/main-dark.png" width="900" alt="Tether のメインウインドウ：左にデバイスのサイドバー、中央にミラーリングされた iPhone、右にインスペクタ">
  </picture>
</p>

Tether は macOS アプリです。デバイスの画面を Mac のウインドウに表示し、そのままタッチや文字入力ができます。
アプリ開発中によく使うツール（ログ、クラッシュレポート、ネットワーク通信、Build & Run、アクセシビリティの
チェック）は、隣のインスペクタにまとまっています。同じデバイスを、Model Context Protocol（MCP）サーバを通じて
Claude Code、Codex、Cursor などの AI コーディングエージェントから、`tether` コマンドを通じてスクリプトや CI
からも利用できます。リスクのある操作は、必ずあなたの承認を経てから実行されます。

> Tether はまだ若いプロジェクトです。いちばん充実しているのはシミュレータで、実機と Android エミュレータは
> 対応範囲がまだ狭くなっています（[デバイス別の対応状況](README.md#what-works-where)を参照）。

> このページは概要、インストール、機能一覧だけを翻訳したものです。最新かつ正確な内容は
> [英語版 README](README.md) を参照してください。アプリの表示は現在英語のみのため、メニューやボタンの名前は
> 英語のまま記載しています。

## インストール

1. [最新リリース](https://github.com/ldakhoa/tether/releases/latest)からディスクイメージをダウンロードし、
   Tether を「アプリケーション」フォルダにドラッグします。Apple シリコン搭載 Mac の macOS 26 が必要で、
   以降は自動でアップデートされます。[ソースからビルド](README.md#building-from-source)することもできます。
2. Tether を開き、サイドバーでシミュレータ、エミュレータ、または接続済みのデバイスを選びます。シミュレータには
   Xcode が必要です（[動作環境](README.md#requirements)を参照）。
3. デバイスをコーディングエージェントに渡すには、MCP サーバをオンにし、Settings ▸ Agents で使いたい
   エージェントの横にある Connect を押します（[エージェントの接続](README.md#connecting-an-agent)を参照）。

Mac アプリを使わず、`tether` コマンド、MCP サーバ、ブラウザページだけが必要な場合は、Homebrew で
インストールしてホストを起動します（[詳しくはこちら](README.md#standalone-cli-and-browser-ui-without-the-mac-app)）。

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

Node.js があれば、`npx @ldakhoa1/tether` でインストールせずに同じホストを起動できます。

## 機能

### コーディングエージェントのために

- **90 以上のツールを備えた MCP サーバ。** エージェントは画面をテキストのアクセシビリティツリーとして読み取り
  （`describe_ui`）、座標を推測するのではなくラベルや識別子でタップし、スリープする代わりに要素の出現を待ち
  （`wait_for`）、フォームに入力し、複数の手順をまとめて実行し、プロジェクトをビルドして実行し、ログと
  クラッシュレポートを読み、ネットワーク通信をキャプチャし、Web ビュー内の要素を CSS セレクタで探してページの
  HTML とコンソールを読み、動作中の UIKit ビューを読み書きし
  （[LookinServer](https://github.com/QMUI/LookinServer) を利用）、画像・動画・Mac のカメラ映像を
  シミュレータのカメラに流し、iPhone Duo を折りたたみ、位置情報・言語・各種デバイス設定を変更できます。
- **主導権は常にあなたに。** サーバはあなたがオンにするまでオフで、ネットワークではなく Mac 上の Unix
  ソケットだけで待ち受けます。アプリのインストールや削除、シミュレータの削除、URL を開く、Web ページでの
  スクリプト実行、アプリのファイルへの書き込みなどの操作は、実行前に確認を求めます。人にしかできない場面
  （Face ID、パスコード、サインイン、購入）では、エージェントはデバイスをあなたに返して待ちます。2 つの
  エージェントが同じデバイスを使うときは順番に操作します。
- **ワンクリックでセットアップ。** Claude Code、Codex、Cursor、VS Code、Antigravity に対応し、その他の
  MCP クライアント向けには貼り付け用のスニペットがあります。エージェントスキルが、Claude Code と Codex に
  ツールの上手な使い方を教えます。

### `tether` コマンド

同じツールを、シェル、スクリプト、CI から使えます。

```sh
tether devices
tether elements                               # 画面をテキストで取得
tether tap "Sign In"
tether wait-for "Welcome" --within 20
tether screenshot -o shot.png
tether fold half-open                         # iPhone Duo シミュレータ
tether logs --level error --last 60
tether build-run MyApp.xcodeproj --scheme MyApp
tether simulator run -- ./ui-tests.sh         # 1 回のジョブ用の一時的なシミュレータ
tether headless                               # ウインドウなし。承認はターミナルで行う
```

`tether call <tool> key=value …` で専用コマンドのないツールも呼び出せ、`tether tools` でツールの一覧を表示
できます。終了ステータスで、ツールの失敗（1）、Tether が起動していない（3）、人が承認を拒否した（4）を区別
できるので、スクリプトは再試行を繰り返さずに止まれます。

### ミラーリングと操作

- デバイスの画面を、本体フレームの中に描いた状態で Mac のウインドウにライブ表示します。
- クリックでタップ、ドラッグでスワイプ、2 本指でピンチ、Mac のキーボードで文字入力（Capture Keyboard を
  使うと、ショートカットを含むすべてのキーがデバイスに送られます）。
- ホーム、ロック、音量、Siri、アプリスイッチャー。Apple Watch シミュレータの Digital Crown と
  サイドボタン。回転。iPhone Duo シミュレータの折りたたみと展開。Android エミュレータの指紋センサーへのタッチ
  （画面ロックと指紋の登録が必要）。デバイスの実寸表示を含むズーム。画面だけのコンパクトウインドウ。
- スクリーンショットと画面収録（MPEG-4 または QuickTime）。本体フレームの有無を選べます。

### iPhone Duo

- iPhone Duo シミュレータは、ミラーの下のバーから折りたたみ・展開できます。Closed、Partially Open、Open
  のほか、Option キーを押している間はボタンの代わりにスライダが現れ、ヒンジを好きな角度にできます。
- フレームを表示しているとき、Duo は Xcode が持つデバイスモデル（シミュレータを動かしている Xcode から
  読み込みます）で描かれ、Device Hub と同じように折りたたみ、展開、画面の切り替えが行われます。開いていても
  閉じていても縮尺は同じです。モデルがない場合、開いた Duo はヒンジで折れ曲がった形で描かれます。ミラーには、
  カバー画面でも内側の画面でも、点灯しているほうが正しい向きで表示されます。
- クリック、タッチ、テキストとしての画面は点灯中の画面に追従するので、どちらの半分でも、ポインタの下に
  描かれている位置にタップが届きます。
- エージェントやスクリプトからも折りたためます（`tether fold half-open`、またはヒンジ角度を度で指定）。
  どちらの画面が使われているかも通知されます。折りたたみには Xcode 27 以降が必要です。

<p align="center">
  <img src="App/Screenshots/duo-fold.gif" width="600" alt="Tether 上の iPhone Duo シミュレータがカバー画面から内側の画面へ開き、再び閉じる様子">
</p>

### すべてのデバイスを 1 つのリストに

- 実機の iPhone と iPad、iOS・iPadOS・watchOS シミュレータ、Android エミュレータを 1 つのサイドバーに
  表示します。並べ替え、フィルタ、折りたためるセクションに対応しています。
- Xcode を開かずにシミュレータを作成、起動、終了、削除できます。
- 使えないデバイスには、その理由と対処方法が表示されます（未ペアリング、デベロッパモードがオフ、再起動後に
  ロックされたまま、接続圏外）。

### ミラーの隣のインスペクタ

| タブ | できること |
| --- | --- |
| Info | モデル、OS、接続方法、識別子、ミラーの動作状況（エンジン、解像度、フレームレート）。 |
| Device Settings | 外観モード、Liquid Glass、文字サイズ、アクセシビリティのオプション、位置情報のシミュレーションと経路の再生、言語と地域。Android エミュレータのバッテリー（残量、充電器、状態、健康状態）、ネットワーク全体の速度・遅延、モバイル通信（データと音声の状態、電波の強さ）、着信と SMS の受信、起動中のエミュレータのスナップショット（名前を付けて状態を保存し、確認のうえで読み込みや削除）。 |
| Apps | インストール済みのアプリ。`.app`、`.ipa`、`.apk` をドロップしてインストール。起動、終了、アンインストール。アプリのデータのダウンロード。 |
| Reports | プロセスとレベルで絞り込めるシステムログ（一時停止と追従に対応）。クラッシュレポートは例外とクラッシュしたスレッドに要約されます。 |
| Network | Tether 自身のプロキシを通して HTTP と HTTPS の通信を記録。ステータス、時間、サイズ、ヘッダ、ボディ。HAR と cURL の書き出し。通信を遅くする・失敗させる（3G、オフライン、任意の遅延と帯域、一部のホストだけに適用も可能）。 |
| Build & Run | Xcode プロジェクトをデバイス向けにビルドして実行。ビルド履歴つき：回数、所要時間の中央値、クリーンビルドとインクリメンタルビルドの比較、失敗。 |
| App Actions | プッシュ通知の送信、権限の付与と取り消し、ステータスバーの上書き、キーチェーンのリセット。 |
| Accessibility | ラベルの欠落、小さすぎるタッチターゲット、コントラストの低いテキスト、ラベルのない画像、重複したラベルを画面から検出。最大の文字サイズでも検査します。VoiceOver の読み上げ順も表示します。 |
| Agent | MCP サーバのスイッチ、接続中のエージェント、このデバイスでエージェントが行った操作。 |

### ビューと Web ページの調査

- **View Inspector**（Device ▸ Inspect Views…）：最前面のアプリをレイヤーごとに分解し、遠近感のある 3D
  またはフラットな 2D で表示します。アウトラインと、検索できるプロパティインスペクタつきです。ブランチを
  閉じるとその中身がキャンバス上の 1 枚の平面にまとまり（可能ならアプリが 1 枚の画像として描きます）、
  キャンバス上でダブルクリックすると開きます。Option を押しながら別のビューにポインタを合わせると、選択中の
  ビューとの距離を測れます。ビューを右クリックすると、そのビューに絞り込む、キャンバスから隠す、クラス名や
  テキストをコピーする、といった操作ができます。
  - iPhone と iPad のシミュレータでは、Tether が調査用に再起動した（Relaunch to Inspect）アプリであれば、
    アプリに SDK を組み込まなくても実際のビューを表示します。UIKit のビューとその Auto Layout 制約、
    SwiftUI 画面のホスティングビューと描画レイヤーが対象です。
  - [LookinServer](https://github.com/QMUI/LookinServer) を組み込んだアプリは、それを通して読み取ります。
  - Tether が再起動していないアプリの場合は、ウインドウがまず確認を求め、代わりにアプリのアクセシビリティ
    要素を表示することもできます。システムアプリ、その他のシミュレータ、Android エミュレータ、Tether で
    操作できる実機もアクセシビリティ要素を表示し、それぞれの要素は画面の該当部分とともに描かれます。
  - ブラウザのページにもあります（More Actions ▸ Inspect Views…、読み取り専用）。LookinServer を組み込んだ
    アプリはアウトラインとプロパティつきの 3D または 2D で、その他のアプリやデバイスはスクリーンショットから
    切り出したアクセシビリティ要素で表示します。
    キャンバスは Mac と同じくアウトラインに従い（閉じたブランチは 1 枚の画像になり、ダブルクリックで開くか
    フォーカスします）、Option を押している間は選択中のビューからポインタの下のビューまでの距離を測り、
    副ボタンのクリックでビューにフォーカスする、キャンバスから隠す、クラス名やテキストをコピーする、が選べます。
- **Web Inspector**（Device ▸ Inspect Web Views…）：Web Views ウインドウが、iPhone または iPad
  シミュレータ上の Safari のページと調査可能な Web ビューをアプリごとに一覧表示し、そのどれに対しても
  Safari 純正の Web Inspector を Tether のウインドウで開きます。インスペクタの要素ピッカーはミラー上で
  使えます。デバイスの画面の上でポインタを動かすとその下の要素がハイライトされ、クリックで選択されます。
  アプリ内の Web ビューは、アプリが `isInspectable` を設定している場合に一覧に表示されます。

### そのほか

- **リモート**：コンパニオンの iPhone・iPad アプリ（[`iOS/`](iOS) にあります）で、Mac 上のデバイスを
  ネットワーク越しにミラーリングして操作できます。ペアリングはコード、QR コード、リンクのいずれかで行います。
- **テーマ**：27 種類の内蔵カラーテーマに加え、自作のテーマも使えます。JSON ファイルとして読み込み・
  書き出しができます。
- **診断情報の書き出し**：バグ報告用です。名前、パス、デバイス識別子は取り除かれます。
- アナリティクスもアカウントもありません。Tether が自分から通信するサーバは、アップデート確認のための
  GitHub だけです。

## そのほかの内容

スクリーンショット、デバイス別の対応状況の表、動作環境、エージェントの接続手順、ソースからのビルド方法、
プロジェクトの構成については、[英語版 README](README.md) をご覧ください。

Tether は [GNU General Public License バージョン 3](LICENSE) のもとで公開されているフリーソフトウェアです。

Tether が役に立ったら、[GitHub でスター](https://github.com/ldakhoa/tether)を付けていただけると、
ほかの人にも見つけてもらいやすくなります。
