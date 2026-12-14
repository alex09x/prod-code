# Maintaining the translations

[README.md](../README.md) is the English source. Translate the whole guide, including
headings, warnings, expected results and the steps between commands. Keep all fenced
examples byte-for-byte identical. Preserve inline commands and values, the absolute
language selector and the install anchor. Resolve local links from this directory.

Review each change in context. After review, use `shasum -a 256 README.md` from the
repository root to record the complete source digest in the translation-source
comment and its first eight characters in the English link label. A digest identifies
the reviewed text even in a squash merge. Run `python3 scripts/ci/check_guide.py`
to check the nine copies and the native download table.
