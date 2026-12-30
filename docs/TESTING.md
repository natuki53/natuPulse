# テスト

[開発資料一覧](../CONTRIBUTING.md) · [開発環境](DEVELOPMENT.md) · [性能計測](PERFORMANCE.md)

## 通常の検査

リポジトリ直下で実行します。[CI](../.github/workflows/ci.yml) ではこれらに加え、リリースビルドとパッケージ作成も確認します。

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo xtask check-assets
```

| 変更した箇所 | 個別に実行するテスト |
|---|---|
| 設定の保存・移行、翻訳、動き、パック形式 | `cargo test --locked -p natupulse-core` |
| 計測値の集計・単位・欠測 | `cargo test --locked -p natupulse-monitor` |
| タスクバー、パネル、設定画面との通信 | `cargo test --locked -p natupulse-app` |
| 画像処理、パック検査、配布対象の判定 | `cargo test --locked -p xtask` |

依存関係を変更した場合は `cargo-deny` を使って `cargo deny check advisories licenses bans sources` を実行します。
許可するライセンスと取得元は [deny.toml](../deny.toml) で管理します。

## Windows の画面・実機テスト

デスクトップにサインインした状態で、次のテストを直列に実行します。実際の計測値や表示環境を使用します。

```powershell
cargo test --locked -p natupulse-app -- --ignored --nocapture --test-threads=1
```

- `gallery` は Win32 互換画面の見本を `target/ui-gallery/` に出力します。`window_lifecycle` は画面の開閉、操作通知、GDI・USER オブジェクト数を確認します。
- `character_motion_banks` は検出したパックの画像と再生範囲を検査します。`preview_timer_at_high_load` は対象の制作パックがあるときだけ実行されます。
- `all_device_panel` と `gpu_readings_survive_real_panel_cycles` は実機の計測を使います。利用できる GPU やカウンターによって結果が異なります。

公開ソースのテストは同梱の棒人間とテスト用の画像データで実行できます。
制作中のパックを使った追加の画像比較は、その素材がそろった環境で `cargo test --locked -p xtask -- --include-ignored` を実行します。

## 手動で確認する項目

修正に関係する行を選び、実行した条件と結果を Pull Request に記載してください。
WinUI のレイアウトは `cargo run --locked -p natupulse-app -- --settings` で実際の設定画面を開いて確認します。

| 対象 | 操作と期待する結果 |
|---|---|
| 通知領域 | 左クリックで使用率パネルが開閉し、右クリックでメニューが開く。サイズを変更しても隣のアイコンを操作できる。 |
| 計測 | 項目を個別に切り替える。無効な項目がパネルと連動先から外れ、全項目をオフにすると待機する。 |
| グラフ・複数 GPU | パネルの開閉や GPU の切り替えを行う。変更前の GPU の値が残らず、欠測区間を線で結ばない。 |
| プレビュー | 疑似負荷を 0% から 100% に変える。タスクバーの動きは実測に連動し続け、タブを移るとプレビューも実測に戻る。 |
| 一時停止 | 手動停止とゲーム・VRChat による自動停止を組み合わせる。自動停止の条件が外れても手動停止は維持される。 |
| 設定画面 | 日本語・英語、ライト・ダーク、狭い画面で文字切れを確認する。キーボードで項目を選び、長い文書を末尾まで読める。 |
| アプリ情報 | 本体の MIT 原文、アバターごとのクレジットと規約、外部ソフトウェアの一覧が別々に開く。 |
| 設定の保存 | アプリを終了して再起動し、言語・テーマ・表示サイズ・計測項目が保持される。 |
