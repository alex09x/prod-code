<!-- translation-source: sha256:f246e75f5a9a4a337d8a85b0b47c30886382bda6f277cefdd8e77952eb6928e4 -->
[English @ f246e75f](../README.md)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../assets/ignite-dark.svg">
    <img src="../assets/ignite-light.svg" width="308" alt="prod-code">
  </picture>
</p>
<h1 align="center">Code&nbsp;here. Build&nbsp;there.</h1>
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

[手動インストール](../docs/distribution.md#check-a-download-by-hand) · [SHA256SUMS](https://github.com/alex09x/prod-code/releases/latest/download/SHA256SUMS)

クライアントとゲートウェイの[バイナリ](https://github.com/alex09x/prod-code/releases/latest)は GNU/Linux x86-64・ARM64（glibc 2.35+）と Apple Silicon 搭載の macOS 向けです。ビルドマシンに Go 1.22+ と対応する `gopls` をインストールします。ノートパソコンには Git が必要です。

信頼できる2台を使います。クライアントはソースをコピーし、ゲートウェイのユーザー権限でコマンドを実行できます。ノート PC の別の端末で `build-box` を SSH ホスト名に置き換え、次のコマンドを実行したままにしてください。

`ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:19400:127.0.0.1:9400 build-box`

両方のマシンでスクリプトをダウンロードし、内容を確認してから実行します。リリースの SHA-256 を照合し、`~/.local/bin` にインストールします。

```sh
curl -fsSLo install.sh https://raw.githubusercontent.com/alex09x/prod-code/main/scripts/packaging/install.sh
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

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md) · [LICENSE-MIT](../LICENSE-MIT) · [LICENSE-APACHE](../LICENSE-APACHE)
