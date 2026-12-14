<!-- translation-source: sha256:4c33a9ff0928cc5416610cc2090d4ac42d2f4a36b881a361bd2f03361363cf35 -->
[English @ 4c33a9ff](../README.md)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · **Русский** · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

# prod-code

Вы редактируете код на ноутбуке. Вторая машина хранит копию проекта, отвечает на запросы о коде и запускает тесты. Попробуйте на примере Go. Тест упадёт, вы перейдёте к определению функции и исправите одну строку.

<a id="install"></a>
## Установка

[Готовые файлы](https://github.com/alex09x/prod-code/releases/latest) для обеих ролей есть под GNU/Linux x86-64 и ARM64 (glibc 2.35+) и macOS на Apple Silicon. Установите Go 1.22+ и совместимый `gopls` на машину для сборки. На ноутбуке нужен Git.

Используйте доверенную частную сеть. Клиенты могут загружать код и выполнять команды от имени пользователя шлюза. Разрешите доступ к TCP 9400 только доверенным клиентам. На обеих машинах замените `192.0.2.10` на частный IP машины для сборки.

На обеих машинах скачайте и прочитайте скрипт перед запуском. Он проверяет SHA-256 из релиза и устанавливает файл в `~/.local/bin`.

```sh
curl -fsSLo install.sh https://raw.githubusercontent.com/alex09x/prod-code/main/scripts/packaging/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### Машина для сборки · оставьте шлюз запущенным

```sh
sh install.sh server
prod-code-server --bind 192.0.2.10:9400 --storage "$HOME/prod-code-workspaces"
```

### Ноутбук · оставьте терминал открытым

```sh
sh install.sh client
export PROD_CODE_REMOTE=192.0.2.10:9400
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

## Редакторы и агенты

Для MCP запустите `prod-code mcp` по stdio из каталога проекта с заданной переменной `PROD_CODE_REMOTE`. Вызовите `code_definition` с `{"symbol":"Double"}`. Установите на шлюзе инструменты для нужных языков. В справочнике описаны Rust, Go, C/C++, Python, TypeScript и Swift, настройки, замеры и ограничения.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md) · [LICENSE-MIT](../LICENSE-MIT) · [LICENSE-APACHE](../LICENSE-APACHE)
