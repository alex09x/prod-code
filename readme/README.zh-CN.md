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

<p align="center">编辑器和 Git 工作区留在笔记本上。另一台机器负责索引代码、构建项目和运行测试。</p>
<p align="center"><a href="#install"><strong>快速开始</strong></a> · <a href="https://prod.codes/prod-code/demo.mp4?v=ignite-mix2">▶ 观看演示</a> · <a href="https://prod.codes/prod-code/">prod.codes</a> · <a href="../REFERENCE.md">参考手册</a></p>

[![观看演示 — prod-code](../assets/demo.webp)](https://prod.codes/prod-code/demo.mp4?v=ignite-mix2)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · **简体中文** · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

## 编辑器收到的结果

**LSP / MCP / CLI** → `prod-code` → `prod-code-server` → `gopls` · `ridx` · `go` · `cargo`

| prod-code | CLI |
|---|---|
| 跳转到定义 → `double.go:2:6` | `prod-code def --symbol Double` |
| 运行单个测试 → `got 5` → `PASS` | `prod-code test TestDouble` |
| 构建包 | `prod-code exec -- go build ./...` |

<a id="install"></a>
## 安装

### 让智能体安装

将以下内容原样复制给能使用终端的智能体。它会询问你要使用哪些机器。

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

[智能体指南](../docs/agent-setup.md) · [纯文本](../scripts/packaging/setup-prompt.txt)

### 通过 SSH 试用一台主机

用以下命令安装客户端和服务端 `brew install alex09x/apps/prod-code`。 安装后不会启动服务。请将 `build-box` 替换为可信的 SSH 别名。服务器上需要安装 Go 和 gopls。在笔记本上运行以下命令并保持终端打开。

`prod-code setup --ssh build-box --language go`

[添加主机和设置登录时启动](../docs/workers.md)

### 手动配置两台机器

[手动安装](../docs/distribution.md#check-a-download-by-hand) · [SHA256SUMS](https://github.com/alex09x/prod-code/releases/latest/download/SHA256SUMS)

客户端和网关均提供适用于 GNU/Linux x86-64 和 ARM64（glibc 2.35+）以及 Apple Silicon 版 macOS 的[预编译文件](https://github.com/alex09x/prod-code/releases/latest)。请在构建机上安装 Go 1.22+ 和兼容的 `gopls`。笔记本需要 Git。

请使用两台可信的机器。客户端可复制源码并以网关用户的身份运行命令。在笔记本上另开终端，将 `build-box` 换成 SSH 主机名，运行以下命令并保持终端打开。

`ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:19400:127.0.0.1:9400 build-box`

在两台机器上下载脚本，检查内容后再运行。脚本会核对发行版的 SHA-256，并将文件安装到 `~/.local/bin`。

```sh
curl -fsSLo install.sh https://prod.codes/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### 构建机 · 保持网关运行

```sh
sh install.sh server
prod-code-server --bind 127.0.0.1:9400 --storage "$HOME/prod-code-workspaces"
```

### 笔记本 · 保持当前终端打开

```sh
sh install.sh client
export PROD_CODE_REMOTE=127.0.0.1:19400
export PROD_CODE_PIN_NODE=remote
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

## 示例实测一次

客户端和网关在同一台 Linux ARM64 机器上通过回环接口通信。每条命令的耗时包含进程启动时间，不包含机器间的网络延迟。

| 修复前测试 | 查找定义 | 修复后测试 |
|---:|---:|---:|
| 1.30 s | 0.66 s | 0.65 s |

Go 1.27.1 · gopls 0.23.0 · [复现](../scripts/ci/native_smoke.py) · `python3 scripts/ci/native_smoke.py v0.3.76 --demo`

## 编辑器和智能体

使用 MCP 时，在项目目录中设置 `PROD_CODE_REMOTE`，通过 stdio 启动 `prod-code mcp`。用参数 `{"symbol":"Double"}` 调用 `code_definition`。网关需要安装各语言的工具。参考手册介绍了 Rust、Go、C/C++、Python、TypeScript 和 Swift 的支持情况、配置、实测数据及限制。

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md)

## 引用

引用所有归档版本时，请使用 [DOI 10.5281/zenodo.23028284](https://doi.org/10.5281/zenodo.23028284)。引用 v0.4.2 时，请参阅 [CITATION.cff](../CITATION.cff) 或复制下方的 BibTeX 条目。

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

## 许可证

您可以选择按照 [MIT](../LICENSE-MIT) 或 [Apache 2.0](../LICENSE-APACHE) 许可证使用 prod-code。
