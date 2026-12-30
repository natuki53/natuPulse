# 性能の測り方

[開発資料一覧](../CONTRIBUTING.md) · [計測の仕組み](ARCHITECTURE.md) · [テスト](TESTING.md)

## 常駐時の負荷を比較する

先に起動中の natuPulse を終了し、リポジトリ直下で次を実行します。スクリプトは対象のアプリを起動し、計測後に終了します。

```powershell
cargo build --release --locked -p natupulse-app
./scripts/measure.ps1 -Exe ./target/release/natuPulse.exe -WarmupSeconds 10 -Seconds 120 -IntervalSeconds 5
```

[measure.ps1](../scripts/measure.ps1) の集計対象は `natuPulse.exe` です。
設定画面を開いた場合は別プロセスの `natuPulse.Settings.exe` も個別に確認してください。

| 出力 | 読み方 |
|---|---|
| `CpuPercentOfOneCore` | 論理プロセッサー 1 個を 100% とした平均 CPU 使用率 |
| `CpuPercentOfAllCores` | 全論理プロセッサーに対する平均 CPU 使用率 |
| `MaxWorkingMB` / `MaxPrivateMB` | サンプル中の最大ワーキングセットと最大プライベートメモリ |
| `FirstGdi` / `LastGdi`、`FirstHandles` / `LastHandles` | 最初と最後の GDI オブジェクト数、ハンドル数 |

## 測定条件をそろえる

1. 比較するビルドで Windows の表示倍率、キャラクター、表示サイズ、連動先、計測項目と間隔をそろえます。
2. パネルを閉じた待機中、パネル表示中、グラフ表示中、設定プレビュー中を別々に測ります。グラフ選択中はパネルを閉じても履歴の収集が続きます。
3. 同じ条件で複数回測り、対象バージョン、計測時間、論理プロセッサー数、各回の値を変更内容と一緒に報告します。

## 画面の開閉とリソース

```powershell
./scripts/leak-check.ps1 -Exe ./target/release/natuPulse.exe -Cycles 30
```

[leak-check.ps1](../scripts/leak-check.ps1) は常駐プロセスの GDI・USER オブジェクト数、ハンドル数、プライベートメモリを開閉前後で比較します。
設定画面を閉じる操作は Win32 互換画面のウィンドウクラスを対象としています。WinUI では別途、設定画面を閉じたときに子プロセスが終了することを確認します。
