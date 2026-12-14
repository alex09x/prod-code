<!-- translation-source: sha256:4c33a9ff0928cc5416610cc2090d4ac42d2f4a36b881a361bd2f03361363cf35 -->
[English @ 4c33a9ff](../README.md)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · **简体中文** · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

# prod-code

在笔记本上编辑代码。另一台机器保存项目副本，响应代码查询并运行测试。下面用一个失败的 Go 测试演示如何跳转到定义并修改一行代码。

<a id="install"></a>
## 安装

客户端和网关均提供适用于 GNU/Linux x86-64 和 ARM64（glibc 2.35+）以及 Apple Silicon 版 macOS 的[预编译文件](https://github.com/alex09x/prod-code/releases/latest)。请在构建机上安装 Go 1.22+ 和兼容的 `gopls`。笔记本需要 Git。

请使用可信的专用网络。客户端可以上传源码并以网关用户的身份运行命令。仅允许可信客户端访问 TCP 9400 端口。将两台机器上的 `192.0.2.10` 替换为构建机的内网 IP。

在两台机器上下载脚本，检查内容后再运行。脚本会核对发行版的 SHA-256，并将文件安装到 `~/.local/bin`。

```sh
curl -fsSLo install.sh https://raw.githubusercontent.com/alex09x/prod-code/main/scripts/packaging/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### 构建机 · 保持网关运行

```sh
sh install.sh server
prod-code-server --bind 192.0.2.10:9400 --storage "$HOME/prod-code-workspaces"
```

### 笔记本 · 保持当前终端打开

```sh
sh install.sh client
export PROD_CODE_REMOTE=192.0.2.10:9400
prod-code status
```

## 从笔记本运行一个测试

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

预期输出为 `got 5`。在编辑器中打开此目录，在相同的环境下将 `prod-code lsp --language go` 设为 Go 语言服务器，从 `Double(3)` 跳转到定义。等效的命令为

```sh
prod-code def --symbol Double
```

在 `double.go` 中将 `n + 2` 改为 `n * 2`，保存后重新运行同一个测试。这次应该通过。

```sh
prod-code test TestDouble
```

## 编辑器和智能体

使用 MCP 时，在项目目录中设置 `PROD_CODE_REMOTE`，通过 stdio 启动 `prod-code mcp`。用参数 `{"symbol":"Double"}` 调用 `code_definition`。网关需要安装各语言的工具。参考手册介绍了 Rust、Go、C/C++、Python、TypeScript 和 Swift 的支持情况、配置、实测数据及限制。

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md) · [LICENSE-MIT](../LICENSE-MIT) · [LICENSE-APACHE](../LICENSE-APACHE)
