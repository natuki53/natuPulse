# 開発ガイド

[開発資料一覧](../CONTRIBUTING.md) · [テスト](TESTING.md) · [リリース](RELEASING.md)

## 開発環境

アプリ全体のビルドには Windows 11 x64 と次のツールを使います。コマンド例は PowerShell 7 用です。

| ツール | 用途 |
|---|---|
| Rust stable（`x86_64-pc-windows-msvc`） | 常駐アプリと開発ツール。最低バージョンは [Cargo.toml](../Cargo.toml) の `rust-version` を参照 |
| Visual Studio Build Tools の「C++ によるデスクトップ開発」と Windows SDK | MSVC リンカー、Windows 向けのビルド |
| .NET 10 SDK x64 | WinUI 3 設定画面の XAML コンパイルと Native AOT。選択条件は [global.json](../ui/global.json) を参照 |

WiX はインストーラーを作るときだけ使用します。通常のビルドには不要です。

## ビルドと起動

リポジトリ直下で PowerShell を開いて実行します。初回は Cargo と NuGet が依存パッケージを取得します。

```powershell
cargo build --locked -p natupulse-app
cargo run --locked -p natupulse-app -- --settings
```

画面右下の通知領域にキャラクターが現れ、設定画面が開きます。設定を閉じても常駐します。
再ビルドする前に、キャラクターの右クリックメニューから［終了］を選んでください。
すでに起動している場合は、既存のプロセスに操作が転送されます。

| 出力先 | 内容 |
|---|---|
| `target/debug/natuPulse.exe` | 常駐アプリ |
| `target/debug/ui/` | 設定画面とランタイム |
| `target/debug/winui-files.txt` | 配布物へコピーする WinUI ファイルの一覧 |

[ui/build.rs](../ui/build.rs) が `dotnet publish` を実行します。WinUI の起動に失敗した場合は Win32 の互換画面に切り替わります。
表示が想定と異なる場合は `%LOCALAPPDATA%\natuPulse\logs\natupulse.log` を確認してください。
開発版とインストール版は同じユーザー設定を使います。

## 起動オプション

| オプション | 動作 |
|---|---|
| `--settings` | 設定画面を開く |
| `--autostart` | サインイン時の自動起動を示す。自動起動の登録自体は［一般］で変更する |
| `--uninstall-cleanup` | アンインストーラー用。実行中のファイルに対応する自動起動登録を削除して終了する |

開発版では `NATUPULSE_DEBUG_PIN_POPUP=1` を設定して起動すると、フォーカスを移しても使用率パネルが閉じません。
更新機能のビルド設定は[リリース手順](RELEASING.md)を参照してください。

## 変更する箇所

- **設定画面** — [SettingsWindow.xaml](../ui/SettingsWindow.xaml) と [コードビハインド](../ui/SettingsWindow.xaml.cs) を編集します。設定項目を追加するときは [Rust 側のモデル](../crates/natupulse-app/src/winui.rs)と [C# 側のモデル](../ui/App.xaml.cs)をそろえます。
- **翻訳** — `assets/locales/ja.json` と `en.json` のキー、`{0}` などの置換位置をそろえ、UTF-8 で保存します。
- **キャラクター** — [パック形式](CHARACTER_FORMAT.md)に従います。開発中にパックを追加した場合は、設定画面を閉じて開き直すと再検出されます。
- **依存関係** — Rust は `Cargo.lock`、WinUI は `ui/packages.lock.json` で固定しています。NuGet の依存を変更した場合は `ui` 内で `dotnet restore --force-evaluate` を実行し、ロックファイルの差分と[同梱ライセンス](../ui/natuPulse.Settings.csproj)を確認します。

Windows に依存しないロジックだけを確認する場合は `cargo test --locked -p natupulse-core` を使えます。
