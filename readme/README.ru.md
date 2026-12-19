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

<p align="center">Редактор и Git остаются на ноутбуке. Вторая машина индексирует код, собирает проект и запускает тесты.</p>
<p align="center"><a href="#install"><strong>Быстрый старт</strong></a> · <a href="https://prod.codes/prod-code/demo.mp4?v=ignite-mix2">▶ Смотреть демо</a> · <a href="https://prod.codes/prod-code/">prod.codes</a> · <a href="../REFERENCE.md">Справочник</a></p>

[![Смотреть демо — prod-code](../assets/demo.webp)](https://prod.codes/prod-code/demo.mp4?v=ignite-mix2)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · **Русский** · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

## Что возвращается в редактор

**LSP / MCP / CLI** → `prod-code` → `prod-code-server` → `gopls` · `ridx` · `go` · `cargo`

| prod-code | CLI |
|---|---|
| Перейти к определению → `double.go:2:6` | `prod-code def --symbol Double` |
| Запустить один тест → `got 5` → `PASS` | `prod-code test TestDouble` |
| Собрать пакет | `prod-code exec -- go build ./...` |

<a id="install"></a>
## Установка

### Установка с помощью агента

Скопируйте блок в чат агента с доступом к терминалу. Менять текст не нужно. Агент сам спросит, какие машины использовать.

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

[Инструкция для агента](../docs/agent-setup.md) · [Текст промпта](../scripts/packaging/setup-prompt.txt)

### Пробный запуск по SSH

Установите обе команды через `brew install alex09x/apps/prod-code`. Службы при этом не запускаются. Замените `build-box` на доверенный SSH-псевдоним. На сервере нужны Go и gopls. Запустите на ноутбуке и оставьте терминал открытым.

`prod-code setup --ssh build-box --language go`

[Добавление серверов и автозапуск](../docs/workers.md)

### Настройка двух машин вручную

[Установка вручную](../docs/distribution.md#check-a-download-by-hand) · [SHA256SUMS](https://github.com/alex09x/prod-code/releases/latest/download/SHA256SUMS)

[Готовые файлы](https://github.com/alex09x/prod-code/releases/latest) для обеих ролей есть под GNU/Linux x86-64 и ARM64 (glibc 2.35+) и macOS на Apple Silicon. Установите Go 1.22+ и совместимый `gopls` на машину для сборки. На ноутбуке нужен Git.

Используйте две доверенные машины. Клиент может копировать код и выполнять команды от имени пользователя шлюза. В отдельном терминале ноутбука замените `build-box` на имя своего SSH-хоста, запустите команду ниже и оставьте терминал открытым.

`ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:19400:127.0.0.1:9400 build-box`

На обеих машинах скачайте и прочитайте скрипт перед запуском. Он проверяет SHA-256 из релиза и устанавливает файл в `~/.local/bin`.

```sh
curl -fsSLo install.sh https://prod.codes/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### Машина для сборки · оставьте шлюз запущенным

```sh
sh install.sh server
prod-code-server --bind 127.0.0.1:9400 --storage "$HOME/prod-code-workspaces"
```

### Ноутбук · оставьте терминал открытым

```sh
sh install.sh client
export PROD_CODE_REMOTE=127.0.0.1:19400
export PROD_CODE_PIN_NODE=remote
prod-code status
```

## Запустите один тест с ноутбука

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

Ожидайте `got 5`. Откройте папку в редакторе. Укажите `prod-code lsp --language go` в качестве языкового сервера Go с тем же окружением. Перейдите от вызова `Double(3)` к определению. Та же операция в терминале

```sh
prod-code def --symbol Double
```

В `double.go` замените `n + 2` на `n * 2`, сохраните файл и повторите тест. Теперь он должен пройти.

```sh
prod-code test TestDouble
```

## Один прогон примера

Клиент и шлюз работали на одной машине Linux ARM64 через loopback. Время каждой команды включает запуск процесса. Задержка сети между машинами не учитывалась.

| Тест до правки | Определение | Тест после правки |
|---:|---:|---:|
| 1.30 s | 0.66 s | 0.65 s |

Go 1.27.1 · gopls 0.23.0 · [Повторить](../scripts/ci/native_smoke.py) · `python3 scripts/ci/native_smoke.py v0.3.76 --demo`

## Редакторы и агенты

Для MCP запустите `prod-code mcp` по stdio из каталога проекта с заданной переменной `PROD_CODE_REMOTE`. Вызовите `code_definition` с `{"symbol":"Double"}`. Установите на шлюзе инструменты для нужных языков. В справочнике описаны Rust, Go, C/C++, Python, TypeScript и Swift, настройки, замеры и ограничения.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md)

## Цитирование

Для ссылки на все архивные версии используйте [DOI 10.5281/zenodo.23028284](https://doi.org/10.5281/zenodo.23028284). Для v0.4.2 откройте [CITATION.cff](../CITATION.cff) или скопируйте запись BibTeX ниже.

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

## Лицензия

Вы можете использовать prod-code по одной из двух лицензий на выбор — [MIT](../LICENSE-MIT) или [Apache 2.0](../LICENSE-APACHE).
