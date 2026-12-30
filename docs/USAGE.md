# natuPulse の使い方

Windows 11 x64 用のタスクバー常駐型パフォーマンスモニターです。

## インストールと起動

| 入手したもの | 起動方法 |
|---|---|
| セットアップ（`-setup.exe` または `.msi`） | インストール後、スタートメニューから natuPulse を起動します。 |
| ポータブル版（`.zip`） | `ui` と `characters` を含むフォルダー全体を展開し、`natuPulse.exe` を起動します。 |

起動すると通知領域にキャラクターが現れます。見つからないときは、時計の近くの **隠れているインジケーター** を開いてください。
常に表示するには、Windows の［設定］→［個人用設定］→［タスクバー］→［その他のシステム トレイ アイコン］で natuPulse をオンにします。

## 使い方

- **左クリック**で使用率パネルを開きます。パネルの［…］からもメニューを開けます。
- **右クリック**で動きの連動先を切り替えたり、計測を一時停止したりできます。初期設定では CPU 使用率に連動します。
- **右クリック →［設定］** で表示や計測項目を変更できます。変更はすぐに反映されます。
- **右クリック →［終了］** で常駐を終了します。設定画面を閉じた後も計測は続きます。

### よく使う設定

| やりたいこと | 設定する場所 |
|---|---|
| キャラクターを変える | ［キャラクター］で「棒人間」（初期設定）か「ミルフィ」を選びます。 |
| キャラクターの動きを試す | ［キャラクター］の［疑似負荷］を動かします。タスクバーの動きは変わりません。［実測に戻す］でプレビューを元に戻せます。 |
| キャラクターを大きくする | ［表示と計測］→［タスクバーの表示サイズ］。80〜235% の範囲で、周囲の空きに合わせて拡大します。 |
| 通信量やディスクの動きを見る | ［表示と計測］でネットワークとストレージをオンにします。送受信・読み書きの速度を確認できます。 |
| 直近の変化をグラフで見る | ［表示と計測］→［パネルの表示形式］→［折れ線グラフ］。直近 60 秒を表示します。 |
| 複数の GPU を見比べる | ［表示と計測］→［計測する GPU］→［すべての GPU］を選びます。 |
| ゲーム中に計測を止める | ［一般］でゲームと VRChat を個別に設定します。自動停止は既定でオフです。 |

起動直後や GPU の切り替え直後は、値がそろうまで少し時間がかかります。取得できない値は「—」で表示されます。
計測項目をすべてオフにするとキャラクターは待機します。

### データと通信

アカウントは不要です。使用率とグラフの履歴はメモリ内で扱い、ファイルへの保存や外部への送信は行いません。
更新確認に対応したビルドでは、手動で確認したとき、または自動確認を有効にしたときに GitHub Releases に接続します。

設定と動作ログは `%LOCALAPPDATA%\natuPulse` に保存されます。ポータブル版も同じ場所を使います。

### クレジットとライセンス

ミルフィ ©有坂みと（@Mito_Arisaka）。元の利用規約に基づく非公式の二次創作イラストです。

［アプリ情報］では本体のライセンス、アバターのクレジットと各作者の利用規約、サードパーティーライセンスを確認できます。
配布フォルダーには本体の `LICENSE`、パックごとの `LICENSE.md`、外部ソフトウェアの `THIRD_PARTY_NOTICES.md` が含まれます。

## アンインストール

- セットアップ版は Windows の［設定］→［アプリ］→［インストールされているアプリ］から削除します。
- ポータブル版は［サインイン時に起動］をオフにし、アプリを終了してから展開先のフォルダーを削除します。

どちらも設定とログは残ります。設定を引き継ぐ場合は `%LOCALAPPDATA%\natuPulse` をそのまま残してください。

## English

On Windows 11 x64, run the installer or extract the entire portable ZIP and launch `natuPulse.exe`.
Click the character in the system tray to see usage. Right-click for settings, pause or exit.
To switch languages, choose **設定 → 一般 → 言語**. If the character is hidden, check the system tray overflow.

Choose the stick figure (default) or Milfy (©有坂みと @Mito_Arisaka, unofficial fan illustration) under **Settings → Character**.

Monitoring works offline. Readings stay in memory. Settings and diagnostic logs are stored in `%LOCALAPPDATA%\natuPulse`.
Open **About** for the app license, avatar credits and links to the creators’ terms, and third-party notices.
