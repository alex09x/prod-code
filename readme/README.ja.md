<!-- translation-source: sha256:4c33a9ff0928cc5416610cc2090d4ac42d2f4a36b881a361bd2f03361363cf35 -->
[English @ 4c33a9ff](../README.md)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · **日本語** · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

# prod-code

ノートパソコンでコードを編集します。もう1台のマシンがプロジェクトのコピーを保持し、コードの問い合わせに応答してテストを実行します。Go のテストが失敗したら、定義に移動して1行修正してみましょう。

<a id="install"></a>
## インストール

クライアントとゲートウェイの[バイナリ](https://github.com/alex09x/prod-code/releases/latest)は GNU/Linux x86-64・ARM64（glibc 2.35+）と Apple Silicon 搭載の macOS 向けです。ビルドマシンに Go 1.22+ と対応する `gopls` をインストールします。ノートパソコンには Git が必要です。

信頼できるプライベートネットワークを使ってください。クライアントはソースコードを送信し、ゲートウェイのユーザー権限でコマンドを実行できます。TCP 9400 への接続は信頼できるクライアントに限定します。両方のマシンで `192.0.2.10` をビルドマシンのプライベート IP に置き換えてください。

両方のマシンでスクリプトをダウンロードし、内容を確認してから実行します。リリースの SHA-256 を照合し、`~/.local/bin` にインストールします。

```sh
curl -fsSLo install.sh https://raw.githubusercontent.com/alex09x/prod-code/main/scripts/packaging/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### ビルドマシン · ゲートウェイを起動したままにします

```sh
sh install.sh server
prod-code-server --bind 192.0.2.10:9400 --storage "$HOME/prod-code-workspaces"
```

### ノートパソコン · この端末を開いたままにします

```sh
sh install.sh client
export PROD_CODE_REMOTE=192.0.2.10:9400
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

## エディターとエージェント

MCP ではプロジェクトのディレクトリで `PROD_CODE_REMOTE` を設定し、stdio 経由で `prod-code mcp` を起動します。`{"symbol":"Double"}` を引数に `code_definition` を呼び出します。ゲートウェイには各言語のツールが必要です。リファレンスには Rust、Go、C/C++、Python、TypeScript、Swift の対応状況、設定、測定値、制約を記載しています。

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md) · [LICENSE-MIT](../LICENSE-MIT) · [LICENSE-APACHE](../LICENSE-APACHE)
