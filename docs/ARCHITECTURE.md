# アーキテクチャ

[開発資料一覧](../CONTRIBUTING.md) · [開発ガイド](DEVELOPMENT.md) · [テスト](TESTING.md)

natuPulse は Windows の通知領域に常駐する Rust アプリです。
計測、キャラクターの再生、設定の保存は `natuPulse.exe` が担当し、設定画面を開いている間だけ WinUI 3 の子プロセスを起動します。

```text
Windows の計測 API
    ↓
計測スレッド（worker.rs） ── 最新値 ──→ UI スレッド（app.rs）
                                         ├─ 通知アイコンとタスクバー描画
                                         ├─ 使用率パネルと履歴
                                         ├─ 設定の保存・読み込み
                                         └─ 匿名パイプ ⇄ natuPulse.Settings.exe
```

| 場所 | 主な責務 |
|---|---|
| [natupulse-core](../crates/natupulse-core/src/) | 設定、アニメーション、翻訳、マニフェスト、素材の配布判定、更新情報の解析 |
| [natupulse-monitor](../crates/natupulse-monitor/src/) | Windows の計測 API、複数 GPU の列挙と集計 |
| [natupulse-app](../crates/natupulse-app/src/) | Win32 メッセージループ、描画、プロセス管理、更新確認 |
| [ui](../ui/) | WinUI 3 と C# による設定画面 |
| [xtask](../crates/xtask/src/) | 画像生成、素材検査、配布ファイルの選別 |

## 計測から描画まで

1. [worker.rs](../crates/natupulse-app/src/worker.rs) が指定間隔で連動先を計測します。パネル表示中またはグラフ選択中は有効な全項目を毎回更新します。それ以外は、前回の全項目更新から 5 秒以上経過した次の計測で全項目を更新します。
2. 計測スレッドが `PostMessageW` で UI スレッドに通知します。パネルは間引いた項目に直近値を使い、取得不可と実測の 0% を区別します。
3. [app.rs](../crates/natupulse-app/src/app.rs) が連動先の値を平滑化し、[animation.rs](../crates/natupulse-core/src/animation.rs) が歩き方と次のコマの時刻を決定します。計測間隔とフレーム間隔は独立しています。
4. `SetTimer` は次のコマの期限に合わせて動きます。実測とプレビューの両方が待機している間はアニメーション用タイマーを止めます。

グラフ選択中は [history.rs](../crates/natupulse-app/src/history.rs) が直近 60 秒の履歴をメモリに保持します。
GPU の変更や計測項目の無効化で該当する履歴を破棄し、グラフを解除すると全履歴を解放します。

### 指標の定義

| 項目 | 取得元と集計方法 |
|---|---|
| CPU | PDH の Processor Utility。利用できない場合は Processor Time |
| GPU | PDH の GPU Engine。GPU ごとに同じエンジンの各プロセス分を合計し、最も高いエンジンの使用率を採用 |
| VRAM | PDH の Dedicated Usage と DXGI の専用ビデオメモリ容量。共有メモリは除外 |
| メモリ | `GlobalMemoryStatusEx` で取得した物理メモリの使用率 |
| ネットワーク | `GetIfTable2` の物理回線ごとに送受信速度をリンク速度で割り、最大の使用率を採用。転送速度は方向別に合算 |
| ストレージ | 物理ディスクごとに 100% から Idle Time を引き、最大の稼働率を採用。読み書き速度は全ディスクの合計 |

GPU の自動選択では専用メモリが最も多いアダプターを使います。全 GPU を選ぶとパネルには個別の値を表示し、
キャラクターの動きには選択した指標の最大値を使います。グラフでは送受信と読み書きをそれぞれ共通の目盛りで表示します。

## タスクバーとキャラクター

[characters.rs](../crates/natupulse-app/src/characters.rs) がパックを検出し、[icons.rs](../crates/natupulse-app/src/icons.rs) が選択中の画像をデコードします。
通知用の `HICON` と拡大描画用の画像を準備し、コマ送りのたびに PNG を読み直す処理を避けています。
素材の構成と再生条件は[パック形式](CHARACTER_FORMAT.md)を参照してください。

- [tray.rs](../crates/natupulse-app/src/tray.rs) は `Shell_NotifyIconW` で通知アイコンを登録し、Explorer の再起動時に再登録します。
- [taskbar.rs](../crates/natupulse-app/src/taskbar.rs) は通知アイコンの位置を取得し、タスクバー上で拡大できる場合に専用スレッドで描画します。クリックとドラッグは Explorer が処理します。
- 位置を特定できない場合やアイコンがトレイ内にある場合は通常の通知アイコンを使います。表示位置と並び順は Windows が管理します。

## 設定画面との通信

[winui.rs](../crates/natupulse-app/src/winui.rs) と [App.xaml.cs](../ui/App.xaml.cs) が匿名パイプで通信します。
本体からは種類 1 バイト、データ長 4 バイト（リトルエンディアン）、本体データの順で送ります。
設定画面からは操作ごとに 1 行のコマンドを返します。

| 種類 | 内容 |
|---|---|
| 1 | 設定値、選択肢、アプリ情報を含む JSON |
| 2 | 128 px 四方のプレビュー画像。アルファ乗算済み BGRA |
| 3 | 表示するコマの番号 |
| 4 | 既存の設定画面を前面に移動 |

プレビューの疑似負荷は専用の再生状態にだけ反映します。通常のコマ送りで転送するのはコマ番号だけです。
アプリ情報の表示内容は [licenses.rs](../crates/natupulse-app/src/licenses.rs) で組み立て、パック文書を開くときは本体がパック番号からファイルを解決します。

設定プロセスを起動できない場合や、起動後 12 秒以内に準備が整わない場合は [Win32 互換画面](../crates/natupulse-app/src/settings_window.rs) に切り替えます。

## 一時停止・保存・更新

- [games.rs](../crates/natupulse-app/src/games.rs) は、自動停止が有効なときに同じ Windows セッションの実行ファイル名を照合します。ゲームと VRChat は別の設定です。[pause.rs](../crates/natupulse-app/src/pause.rs) は手動停止の状態も独立して扱います。
- 設定は `%LOCALAPPDATA%\natuPulse\settings.json` に保存します。一時ファイルから置き換え、破損したファイルは `settings.json.broken` に退避します。
- 二重起動時は、既存のインスタンスにパネルまたは設定画面の表示を依頼します。サインイン時の起動は現在のユーザーの Run キーで管理します。
- [updater.rs](../crates/natupulse-app/src/updater.rs) はビルド時に指定した GitHub リポジトリから更新情報を取得します。[リリース手順](RELEASING.md)にビルド条件を記載しています。
