<!-- translation-source: sha256:4c33a9ff0928cc5416610cc2090d4ac42d2f4a36b881a361bd2f03361363cf35 -->
[English @ 4c33a9ff](../README.md)

[English](https://github.com/alex09x/prod-code/blob/main/README.md) · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · **العربية**

# prod-code

حرّر الشيفرة على حاسوبك المحمول. يحتفظ جهاز ثانٍ بنسخة من المشروع ويجيب عن استعلامات الشيفرة ويشغّل الاختبارات. في مثال Go التالي ستنتقل من اختبار فاشل إلى تعريف الدالة وتصحّح سطرًا واحدًا.

<a id="install"></a>
## التثبيت

تتوفر [ملفات تنفيذية](https://github.com/alex09x/prod-code/releases/latest) للعميل والبوابة على GNU/Linux بمعماريتي x86-64 وARM64 مع glibc 2.35+، وعلى macOS بمعالجات Apple Silicon. ثبّت Go 1.22+ وإصدارًا متوافقًا من `gopls` على جهاز البناء. يحتاج الحاسوب المحمول إلى Git.

استخدم شبكة خاصة موثوقة. يستطيع العملاء رفع الشيفرة وتنفيذ الأوامر بصلاحيات مستخدم البوابة. اقصر الوصول إلى منفذ TCP 9400 على العملاء الموثوقين. على الجهازين استبدل `192.0.2.10` بعنوان IP الخاص بجهاز البناء.

نزّل السكربت على الجهازين وراجعه قبل تشغيله. يتحقق من قيمة SHA-256 للإصدار ويثبّت الملف في `~/.local/bin`.

```sh
curl -fsSLo install.sh https://raw.githubusercontent.com/alex09x/prod-code/main/scripts/packaging/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### جهاز البناء · اترك البوابة قيد التشغيل

```sh
sh install.sh server
prod-code-server --bind 192.0.2.10:9400 --storage "$HOME/prod-code-workspaces"
```

### الحاسوب المحمول · أبقِ هذه الطرفية مفتوحة

```sh
sh install.sh client
export PROD_CODE_REMOTE=192.0.2.10:9400
prod-code status
```

## شغّل اختبارًا واحدًا من الحاسوب المحمول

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

ستظهر رسالة `got 5`. افتح المجلد في محرّرك واضبط `prod-code lsp --language go` ليكون خادم لغة Go في البيئة نفسها، ثم انتقل من `Double(3)` إلى تعريفها. والأمر المكافئ في الطرفية هو

```sh
prod-code def --symbol Double
```

في ملف `double.go` استبدل التعبير `n + 2` بالتعبير `n * 2` واحفظ الملف ثم أعد تشغيل الاختبار نفسه. من المفترض أن ينجح الآن.

```sh
prod-code test TestDouble
```

## المحرّرات والوكلاء

لاستخدام MCP اضبط `PROD_CODE_REMOTE` في مجلد المشروع وشغّل `prod-code mcp` عبر stdio. استدعِ `code_definition` بالوسيط `{"symbol":"Double"}`. تحتاج البوابة إلى أدوات كل لغة. يغطّي الدليل المرجعي لغات Rust وGo وC/C++ وPython وTypeScript وSwift والإعدادات والقياسات والقيود.

[docs/distribution.md](../docs/distribution.md) · [REFERENCE.md](../REFERENCE.md) · [editors/zed/README.md](../editors/zed/README.md) · [editors/pi](../editors/pi) · [CONTRIBUTING.md](../CONTRIBUTING.md) · [LICENSE-MIT](../LICENSE-MIT) · [LICENSE-APACHE](../LICENSE-APACHE)
