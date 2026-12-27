<p align="center">
  <img src="docs/assets/omnihand.svg" alt="OmniHand — MCP / SSH / SFTP" width="100%">
</p>

<p align="center">
  <a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.ja.md">日本語</a>
  <br>
  <a href="https://tanyong-dev.github.io/OmniHand/?lang=ja">公式サイト</a> · <a href="https://github.com/tanyong-dev/OmniHand/releases/tag/v0.16.0">ダウンロード v0.16.0</a>
</p>

**OmniHand は、Mac から人と AI が同じ Windows PC を操作するためのツールです。** 画面を見ながら MCP 経由で AI に作業を任せ、判断が必要になったら自分で引き継げます。既存の SSH 設定を使えば、コマンドの実行やファイル転送もできます。

> 「テスト PC でデモ版を起動し、設定画面を撮影して、新しいログと GPU 使用率を見せて。ダイアログが出たら操作を止めてください。」

**開発プレビュー · macOS → Windows x64** · 現在は LAN 内で利用できます。アプリの表示言語は中国語です。

[セットアップ](#セットアップ) · [MCP ツール（英語）](docs/mcp.md) · [セキュリティ](SECURITY.md) · [貢献ガイド](CONTRIBUTING.md)

## 人と AI が同じ接続を使う

| 手元のコンソール | AI エージェント |
| :--- | :--- |
| 映像を確認し、最大 30 秒前まで見返す | ウィンドウを探し、撮影して操作結果を確認する |
| CPU、メモリ、GPU とログを見比べる | プロセスと実行結果を照合し、出力を集める |
| 信頼できるテスト用パッケージを選ぶ | 検証済みの同じビルドを 2〜8 台で並列実行する |
| 既存の OpenSSH 設定を使う | そのアカウントの権限でコマンドを実行し、ファイルを転送する |

**デスクトップ全体は閲覧専用です。** 操作にはアプリのウィンドウを選び、その都度新しく撮影した画像を使います。Windows 側でいつでも共有を停止できます。

## ロードマップ

目標は、各端末に OmniHand を一つ入れるだけで、人も AI も必要な作業を終えられることです。次の機能は計画段階です。

- **映像を直接操作**：ライブ映像の上でマウス移動、ドラッグ、スクロール、連続入力。デスクトップ全体の操作には別途許可を求めます。
- **外出先から接続**：端末を認証し、直接通信できない場合は暗号化された中継を利用します。
- **双方向の操作**：まず Windows から Mac を操作できるようにし、ファイル転送や端末の設定もアプリ内で完結させます。
- **操作の引き継ぎ**：人が操作中は AI の入力を止め、再開時には現在の画面を AI が確認します。

[具体的な利用シナリオ（英語）→](ROADMAP.md)

## セットアップ

同じ信頼できる LAN 上の 2 台に Git と安定版 Rust を用意し、同じリビジョンをビルドします。

### 1. Windows 側で共有を開始

Windows x64 に MSVC C++ ビルドツールと Windows SDK をインストールし、PowerShell で実行します。

```powershell
git clone https://github.com/tanyong-dev/OmniHand.git
cd OmniHand
cargo build --locked --release --bin device-desk --bin device-agent
.\target\release\device-desk.exe
```

LAN のアドレスを選び、承認モード（审批授权）のまま「开启共享」を押します。既定のポートは TCP 47321 です。

### 2. Mac から接続

macOS 14 以降で Swift を含む Xcode Command Line Tools を用意します。

```sh
git clone https://github.com/tanyong-dev/OmniHand.git
cd OmniHand
bash scripts/build-console.sh
open bin/OmniHand.app
```

Windows のアドレスを追加し、「连接设备」を押します。両画面の確認コードが全 8 組とも一致したら承認します。「窗口」でアプリをプレビューできます。SSH の設定は任意です。

### 3. AI に読み取りだけを依頼

Mac の「复制 MCP 配置」で設定をコピーし、stdio MCP 対応クライアントに追加します。コンソールは起動したままにしてください。

> ペアリング済みの端末を一覧にし、接続中のテスト PC の CPU と GPU の使用率を教えてください。アプリの起動やキー・マウス入力はしないでください。

端末同士は直接通信します。AI クライアントはツールの結果をモデル提供者に送ることがあります。[共有範囲](SECURITY.md)をご確認ください。

再現手順の共有、翻訳の改善、異なるディスプレイでの動作確認も歓迎します。[貢献ガイド](CONTRIBUTING.md)

## ライセンス · [MITNC-1.1](LICENSE)

私たちは、公開された知識の恩恵を受ける人は、他の人がその知識に触れ、共有する機会も尊重すべきだと考えています。第 2 条の除外対象を除き、個人も企業もライセンス条件に従って OmniHand を無償で利用・改変・配布できます。商用利用も可能です。再配布時は著作権表示、ライセンス全文、必要な識別子を保持してください。

**NC は No Capture の略です。** 第 2 条では、特定の行為に基づいて一部の AI 組織とその関係者への許諾を制限しています。このため、ソースコードは公開されていますが、OSI のオープンソース定義には該当しません。詳細は[ライセンス原文](LICENSE)をご覧ください。
