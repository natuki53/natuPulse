<img src="assets/icons/natupulse-64.png" width="56" height="56" align="right" alt="">

# natuPulse

Windows 11 のタスクバーで、PC の負荷に合わせて小さな棒人間が歩いたり走ったりします。
キャラクターをクリックすると、CPU・GPU・メモリ・VRAM・ネットワーク・ストレージの状態を確認できます。

**Windows 11 x64** · 日本語 / English · [MIT License](LICENSE)

[使い方](docs/USAGE.md) · [開発ガイド](docs/DEVELOPMENT.md) · [開発に参加する](CONTRIBUTING.md) · [English](#english)

## できること

- **負荷を動きで確認**　CPU など 6 項目から連動先を選べます。設定画面では負荷を変えながらキャラクターの動きを試せます。
- **クリックして詳細を表示**　バー、数値、直近 60 秒の折れ線グラフを切り替えられます。複数の GPU の使用率やネットワークの送受信速度も表示できます。
- **必要なときに一時停止**　手動で停止するほか、ゲームや VRChat の起動に合わせた自動停止を個別に設定できます。
- **キャラクターを選択**　最初は棒人間です。［設定］→［キャラクター］で「ミルフィ」に切り替えられます。

計測にアカウントやネット接続は不要です。計測値はメモリ内で扱い、保存や外部送信は行いません。

## 始め方

### 配布ファイルから起動する

セットアップ版はインストール後にスタートメニューから起動します。
配布ファイルには署名がないため、初回に Windows の確認画面が出ることがあります。入手元が正しいことと、`SHA256SUMS.txt` との一致を確認してください。
ポータブル版は ZIP 全体を展開し、`natuPulse.exe` を実行します。

通知領域のキャラクターを左クリックすると使用率パネルが開きます。右クリックでメニューを開けます。
表示位置の変更や計測項目の設定は[使い方](docs/USAGE.md)をご覧ください。

### ソースコードから起動する

Rust（MSVC x64）、Visual Studio の C++ ビルドツール、Windows SDK、.NET 10 SDK を用意し、リポジトリ直下で実行します。

```powershell
cargo run --locked -p natupulse-app -- --settings
```

[開発環境](docs/DEVELOPMENT.md) · [テスト手順](docs/TESTING.md) · [キャラクターパックの形式](docs/CHARACTER_FORMAT.md)

## クレジットとライセンス

［設定］→［アプリ情報］からそれぞれの詳細を開けます。

- **natuPulse 本体** — ソースコードとオリジナルの[棒人間](assets/characters/placeholder/LICENSE.md)には [MIT License](LICENSE) が適用されます。
- **ミルフィ** — ©有坂みと（@Mito_Arisaka）。[利用規約](https://drive.google.com/file/d/1YQ5MfqjJarzst3er1_DUrLo5Cv7Q8-FN/view)に基づく非公式の二次創作イラストで、3D モデルは含みません。詳細は[パックの説明](assets/characters/milfy/LICENSE.md)をご覧ください。
- **アバターのクレジット・利用規約** — 各作者が公開している規約と、パックごとの `LICENSE.md` をご確認ください。第三者のアバター素材は本体の MIT ライセンスの対象外です。
- **サードパーティーライセンス** — 使用しているソフトウェアと著作権表示は[ライセンス一覧](THIRD_PARTY_NOTICES.md)にまとめています。

natuPulse は独立したプロジェクトです。VRChat および各アバターの作者・販売者との提携はありません。

## English

natuPulse is a Windows 11 x64 system tray monitor. A stick figure walks or runs as the load changes.
You can switch to Milfy under **Settings → Character**.
Click it to see CPU, GPU, memory, VRAM, network and disk activity. Right-click to choose a metric, pause monitoring or open **Settings**.

For the portable version, extract the entire ZIP and run `natuPulse.exe`. If the character is hidden, open the system tray overflow.
Switch to English under **設定 → 一般 → 言語**. Monitoring works offline. Readings stay in memory on your PC.

To build from source, install Rust with the x64 MSVC toolchain, Visual Studio C++ Build Tools, the Windows SDK and the .NET 10 SDK.
Run `cargo run --locked -p natupulse-app -- --settings` from the repository root.

The [MIT License](LICENSE) covers the source code and original Stick Figure artwork. Milfy (©有坂みと @Mito_Arisaka) is an unofficial fan illustration under [its own terms](assets/characters/milfy/LICENSE.md). See **About → Avatar credits and terms of use** for creators’ terms and [third-party notices](THIRD_PARTY_NOTICES.md) for software dependencies.
