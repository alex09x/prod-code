<!-- translation-source: sha256:4cea71980a327ecff8a0b8af3495770414678d1e521382c79ecb2823f8241cfb -->
[English @ 4cea7198](../README.md)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../assets/ignite-dark.svg">
    <img src="../assets/ignite-light.svg" width="308" alt="prod-code">
  </picture>
</p>
<h1 align="center">Code&nbsp;here. Build&nbsp;there.</h1>
[![Indexed on TensorBlock MCP Index](https://mcp-index.tensorblock.co/v1/servers/github-alex09x-prod-code-4848bdd7/badge.svg)](https://www.tensorblock.co/mcp/servers/github-alex09x-prod-code-4848bdd7)

<p align="center">エディタと Git の作業ツリーはノート PC に置いたまま、別のマシンでコードの索引作成、ビルド、テストを実行します。</p>
<p align="center"><a href="#install"><strong>クイックスタート</strong></a> · <a href="https://prod.codes/prod-code/demo.mp4?v=ignite-mix2">▶ デモを見る</a> · <a href="https://prod.codes/prod-code/">prod.codes</a> · <a href="../REFERENCE.md">リファレンス</a></p>

[![デモを見る — prod-code](../assets/demo.webp)](https://prod.codes/prod-code/demo.mp4?v=ignite-mix2)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · **日本語** · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

## エディタに返る結果

**LSP / MCP / CLI** → `prod-code` → `prod-code-server` → `gopls` · `ridx` · `go` · `cargo`

| prod-code | CLI |
|---|---|
| 定義へ移動 → `double.go:2:6` | `prod-code def --symbol Double` |
| テストを1件実行 → `got 5` → `PASS` | `prod-code test TestDouble` |
| パッケージをビルド | `prod-code exec -- go build ./...` |

<a id="install"></a>
## インストール

### エージェントにインストールを依頼する

ターミナルを操作できるエージェントに以下の文をそのまま貼り付けます。使用するマシンはエージェントが確認します。

```text
Install prod-code on this computer and the build hosts I choose.
Follow https://github.com/alex09x/prod-code/blob/main/docs/agent-setup.md
Ask for my SSH aliases, language, editor and whether I want a trial
or a persistent setup. Show the plan and ask before making changes.
Use existing SSH trust and matching verified releases. Keep gateways
private. Never request secrets in chat or overwrite unrelated settings.
Test each host with a disposable project before using my repositories.
Report the executor, definition and test results, failures and rollback.
```

[エージェント向けガイド](../docs/agent-setup.md) · [プレーンテキスト](../scripts/packaging/setup-prompt.txt)

### SSH で 1 台のホストを試す

両方のコマンドをインストールします `brew install alex09x/apps/prod-code`。 サービスは起動しません。 `build-box` を信頼できる SSH エイリアスに置き換えます。ホストには Go と gopls が必要です。ノート PC で次のコマンドを実行し、ターミナルを開いたままにします。

`prod-code setup --ssh build-box --language go`

[ホストの追加とログイン時の起動](../docs/workers.md)

### 2 台のマシンを手動で設定する

[手動インストール](../docs/distribution.md#check-a-download-by-hand) · [SHA256SUMS](https://github.com/alex09x/prod-code/releases/latest/download/SHA256SUMS)

クライアントとゲートウェイの[バイナリ](https://github.com/alex09x/prod-code/releases/latest)は GNU/Linux x86-64・ARM64（glibc 2.35+）と Apple Silicon 搭載の macOS 向けです。ビルドマシンに Go 1.22+ と対応する `gopls` をインストールします。ノートパソコンには Git が必要です。

信頼できる2台を使います。クライアントはソースをコピーし、ゲートウェイのユーザー権限でコマンドを実行できます。ノート PC の別の端末で `build-box` を SSH ホスト名に置き換え、次のコマンドを実行したままにしてください。

`ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:19400:127.0.0.1:9400 build-box`

両方のマシンでスクリプトをダウンロードし、内容を確認してから実行します。リリースの SHA-256 を照合し、`~/.local/bin` にインストールします。

```sh
curl -fsSLo install.sh https://prod.codes/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### ビルドマシン · ゲートウェイを起動したままにします

```sh
sh install.sh server
prod-code-server --bind 127.0.0.1:9400 --storage "$HOME/prod-code-workspaces"
```

### ノートパソコン · この端末を開いたままにします

```sh
sh install.sh client
export PROD_CODE_REMOTE=127.0.0.1:19400
export PROD_CODE_PIN_NODE=remote
prod-code status
```

## ノートパソコンからテストを1件実行

```sh
mkdir pc-demo && cd pc-demo
git init -q
printf 'module example.org/demo\n\ngo 1.22\n' > go.mod
printf 'package demo\nfunc Double(n int) int { return n + 2 }\n' > double.go
cat > double_test.go <<'GO'
package demo
import "testing"
func TestDouble(t *testing.T) {
    if got := Double(3); got != 6 { t.Fatalf("got %d", got) }
}
GO
prod-code test TestDouble
```

`got 5` と表示されます。このフォルダーをエディターで開き、同じ環境で `prod-code lsp --language go` を Go の言語サーバーに設定します。`Double(3)` から定義に移動してください。端末では次のコマンドを使います。

```sh
prod-code def --symbol Double
```

`double.go` の `n + 2` を `n * 2` に変更して保存し、同じテストを再実行します。今度は成功するはずです。

```sh
prod-code test TestDouble
```

## サンプルを1回実行した結果

同じ Linux ARM64 マシン上でクライアントとゲートウェイをループバック接続しました。各コマンドの所要時間にはプロセスの起動を含み、マシン間の通信遅延は含みません。

| 修正前 | 定義の検索 | 修正後 |
|---:|---:|---:|
| 1.30 s | 0.66 s | 0.65 s |

Go 1.27.1 · gopls 0.23.0 · [再現手順](../scripts/ci/native_smoke.py) · `python3 scripts/ci/native_smoke.py v0.3.76 --demo`

## エディターとエージェント

MCP ではプロジェクトのディレクトリで `PROD_CODE_REMOTE` を設定し、stdio 経由で `prod-code mcp` を起動します。`{"symbol":"Double"}` を引数に `code_definition` を呼び出します。ゲートウェイには各言語のツールが必要です。リファレンスには Rust、Go、C/C++、Python、TypeScript、Swift の対応状況、設定、測定値、制約を記載しています。

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md)

## 引用方法

アーカイブされた全バージョンをまとめて引用する場合は [DOI 10.5281/zenodo.23028284](https://doi.org/10.5281/zenodo.23028284) を使用してください。v0.4.2 を引用する場合は [CITATION.cff](../CITATION.cff) を参照するか、以下の BibTeX エントリをコピーしてください。

```bibtex
@software{panasenko_2026_25305077,
  author       = {Panasenko, Alexander},
  title        = {prod-code — Remote Code Intelligence for Fleets of Coding Agents},
  month        = dec,
  year         = 2026,
  publisher    = {Zenodo},
  version      = {0.4.2},
  doi          = {10.5281/zenodo.25305077},
  url          = {https://doi.org/10.5281/zenodo.25305077},
}
```

## ライセンス

prod-code は [MIT](../LICENSE-MIT) または [Apache 2.0](../LICENSE-APACHE) のいずれかを選んで利用できます。
