# サードパーティーライセンス / Third-party notices

## アプリ本体 / Application

natuPulse の実行ファイル（natuPulse.exe）には、次のオープンソースソフトウェアが組み込まれています。
複数のライセンスから選べるもの（"MIT OR Apache-2.0" など）は、natuPulse では MIT ライセンスを選択して利用しています。

natuPulse.exe includes the following open-source software. Where a component is offered under a choice
of licenses (e.g. "MIT OR Apache-2.0"), natuPulse uses it under the MIT License.

### serde, serde_core · 1.0.230

- MIT OR Apache-2.0
- The Serde developers
- <https://github.com/serde-rs/serde>

### serde_json · 1.0.157

- MIT OR Apache-2.0
- The Serde developers
- <https://github.com/serde-rs/json>

### itoa · 1.0.19

- MIT OR Apache-2.0
- David Tolnay
- <https://github.com/dtolnay/itoa>

### zmij · 1.0.23

- MIT
- David Tolnay
- <https://github.com/dtolnay/zmij>

### memchr · 2.8.4

- Unlicense OR MIT
- Copyright (c) 2015 Andrew Gallant
- <https://github.com/BurntSushi/memchr>

### windows-rs · 0.101.0

windows, windows-core, windows-result, windows-strings, windows-link,
windows-collections, windows-future, windows-numerics, windows-threading,
windows-time, windows-reference

- MIT OR Apache-2.0
- Copyright (c) Microsoft Corporation
- <https://github.com/microsoft/windows-rs>

## 設定画面 / Settings window

`ui/natuPulse.Settings.exe` とランタイムのライセンスおよび著作権表示は、配布版の `ui/licenses/` に同梱しています。

Additional licenses and notices for the settings window are included in `ui/licenses/`.

### Windows Community Toolkit · 8.3.261208

CommunityToolkit.WinUI.Controls.SettingsControls, Extensions, Helpers, Triggers

- MIT
- © .NET Foundation and Contributors
- <https://github.com/CommunityToolkit/Windows>

### CommunityToolkit.Common · 8.2.1

- MIT
- © .NET Foundation and Contributors
- <https://github.com/CommunityToolkit/dotnet>

### .NET Native AOT · 10.0.16

- MIT
- .NET Foundation and Contributors
- `dotnet.txt`, `dotnet-notices.txt`
- <https://github.com/dotnet/runtime>

### Windows App SDK, WinUI 3 · 2.7.2

- Microsoft Corporation
- `windows-app-sdk.txt`, `windows-app-sdk-notices.txt`, `winui-notices.txt`
- <https://github.com/microsoft/WindowsAppSDK>

### Microsoft.Web.WebView2 · 1.0.3719.77

- Microsoft Corporation
- `webview2.txt`, `webview2-notices.txt`
- <https://www.nuget.org/packages/Microsoft.Web.WebView2>

## インストーラー / Installers

MSI と EXE セットアップは WiX Toolset v5（Microsoft Reciprocal License, MS-RL）で作成しています。
インストーラーには WiX が提供する標準のセットアップ画面とカスタムアクションが含まれます。

<https://github.com/wixtoolset/wix>

The MSI and the EXE setup are built with WiX Toolset v5 (Microsoft Reciprocal License, MS-RL) and contain
the standard bootstrapper UI and custom actions it provides.

---

## MIT License (text)

This text applies to the components used under the MIT License, with their respective copyright notices.

```
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 開発用の依存関係 / Build-time dependencies

以下のツールとライブラリはビルドと開発にのみ使用し、配布物には含めません。

The following components are used only during development and are excluded from distribution.

- Build tools — serde_derive, windows-implement, windows-interface, proc-macro2, quote, syn, unicode-ident
- `crates/xtask` — adler2, bitflags, cfg-if, crc32fast, fdeflate, flate2, miniz_oxide, png, simd-adler32
