# リリース手順

[開発資料一覧](../CONTRIBUTING.md) · [テスト](TESTING.md) · [素材の取り扱い](CHARACTER_RIGHTS.md)

## 1. 変更内容を確認する

- [Cargo.toml](../Cargo.toml) の `workspace.package.version` と `Cargo.lock` のバージョンをそろえます。ベータ版は `0.1.0-beta.1` のように書きます。MSI の内部番号だけは数字のみ（`0.1.0`）になります。
- 依存関係を変更した場合は、`cargo tree -p natupulse-app -e normal` と [NuGet のロックファイル](../ui/packages.lock.json) を基に、[サードパーティー一覧](../THIRD_PARTY_NOTICES.md)、[画面の表示内容](../crates/natupulse-app/src/licenses.rs)、[同梱ファイルの定義](../ui/natuPulse.Settings.csproj)を更新します。
- [素材の登録情報](../assets/characters/registry.json)と各パックの公開範囲を確認し、[通常の検査](TESTING.md)を実行します。

## 2. ローカルで配布物を作る

Windows x64 のリポジトリ直下で実行します。[ビルドスクリプト](../scripts/build-release.ps1) は WiX を復元し、ZIP、MSI、EXE セットアップ、チェックサムを作成します。

```powershell
./scripts/build-release.ps1
```

**出力先の直下にある既存ファイルは開始時に削除されます。** 既定の出力先は `dist/` です。
別の出力先には専用の空ディレクトリを指定します。次の例ではインストーラーを省略します。

```powershell
./scripts/build-release.ps1 -OutDir target/portable-check -SkipInstallers
```

| ファイル | 内容 |
|---|---|
| `natuPulse-<version>-x64.zip` | ポータブル版。`ui/` と `characters/` を含む |
| `natuPulse-<version>-x64.msi` | ユーザー単位のインストーラー。既定の配置先は `%LOCALAPPDATA%\Programs\natuPulse` |
| `natuPulse-<version>-x64-setup.exe` | MSI を含む WiX Burn セットアップ |
| `SHA256SUMS.txt` | 各配布ファイルの SHA-256 |

## 3. 配布内容を検査する

- 配布物の `README.md` には[利用者向けガイド](USAGE.md)が入ります。ソースコードのない環境で起動手順をたどれることを確認します。
- `stage/characters/registry.json` とパックの一覧が一致し、配布対象の素材だけが含まれることを確認します。`registry.local.json`、制作データ、作業用メモは配布しません。
- ZIP を別の場所に展開し、キャラクター表示、設定画面、パック文書、サードパーティー一覧と `ui/licenses/` を確認します。
- テスト環境で新規インストール、旧版からの更新、アンインストールと自動起動登録の解除を確認します。
- 配布ファイルの最終版から `SHA256SUMS.txt` を生成し、`Get-FileHash -Algorithm SHA256` の結果と照合します。

### 署名とアプリ内更新

標準のスクリプトとワークフローには署名処理がありません。署名する場合は、アプリ本体と設定画面、MSI、セットアップの順にビルド工程へ組み込み、署名後にチェックサムを再生成します。証明書や秘密鍵はリポジトリに含めません。

以下は[更新処理](../crates/natupulse-app/src/updater.rs)がビルド時に読み込む任意の環境変数です。

| 変数 | 用途 | 未設定時 |
|---|---|---|
| `NATUPULSE_UPDATE_REPO` | 更新元の GitHub リポジトリを `owner/repo` で指定 | 更新確認を無効化 |
| `NATUPULSE_SIGNER_SUBJECT` | 更新用 MSI に期待する署名者名 | 更新時はリリースページを案内 |

アプリ内更新には `-x64.msi` で終わるファイルと `SHA256SUMS.txt` を使います。
本体はハッシュと Authenticode 署名、署名者名を検証した後に MSI を実行します。

## 4. 下書きを確認する

[Release ワークフロー](../.github/workflows/release.yml) は `v<version>` タグの push で起動します。
タグと Cargo のバージョンが一致すると、テストとパッケージ作成を実行し、GitHub Releases に下書きを作成します。`-` を含む版はプレリリースとして登録されます。
添付ファイル、署名の有無、チェックサム、リリースノートを確認してから手動で公開します。
