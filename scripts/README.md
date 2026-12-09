# Verification scripts

- `probe-extension-macos.py` runs on native macOS with Python 3 and Xcode command-line tools. It checks Darwin filesystem and process behavior for extension installation and launch using temporary fixtures.
- `verify-extension-editor-macos.py` runs on native macOS with Python 3.11+ and freshly built `gev` and `gev-editor` binaries. It installs the actual editor under an isolated home, compares registered and direct dumps, and removes the registration.
