# キャラクターパックの形式

[開発資料一覧](../CONTRIBUTING.md) · [素材の取り扱い](CHARACTER_RIGHTS.md) · [テスト](TESTING.md)

パックは開発時に `assets/characters/<id>/`、配布時に実行ファイルと同じ階層の `characters/<id>/` に配置します。
動作する例は[棒人間のマニフェスト](../assets/characters/placeholder/manifest.json)です。

```text
example/
├─ manifest.json
├─ LICENSE.md
├─ preview.png        任意の見本画像
└─ frames/
   ├─ idle.png        任意の待機画像
   ├─ run_00.png
   └─ run_01.png
```

## 最小構成

次の例は `frames/run_00.png` と `frames/run_01.png` の 2 枚を順に再生します。
別途、パック内の `LICENSE.md` と、`rights_id` に対応する[素材の登録](CHARACTER_RIGHTS.md)が必要です。

```json
{
  "format_version": 1,
  "id": "example",
  "name": { "en": "Example", "ja": "サンプル" },
  "rights_id": "example",
  "frames": ["frames/run_00.png", "frames/run_01.png"]
}
```

- `id` はディレクトリ名と一致させます。英小文字・数字・ハイフンで 1〜64 文字とし、先頭と末尾のハイフンは避けます。`rights_id` も同じ文字種と長さです。
- `name.en` は必須です。`name.ja` を省略すると英語名を表示します。
- `frames` は 2〜24 枚です。画像はパック内の相対パスで指定します。絶対パス、`.`、`..` は使えません。

## 表示と再生のオプション

| キー | 指定方法 |
|---|---|
| `idle_frame` | 待機時や一時停止時の PNG。省略時は先頭フレームを使用 |
| `walk_frames` | 歩行時の PNG を 2〜24 枚指定。省略時は低負荷でも `frames` を使用 |
| `jog_frames` | 小走り 5 段階の配列。歩行に近い順に並べ、各段階の枚数は歩行・走行とそろえる |
| `speed_profile` | `default` または `stride`。歩行と走行の枚数が同じ場合は既定で `stride` |
| `frame_rate_scale` | 再生速度の倍率。0.25〜4.0、既定値は 1.0 |
| `tint` | `auto` で透明度を使った単色表示、`none` で元の色を使用 |
| `scaling` | `smooth` で補間、`pixel` で最近傍拡大・縮小 |

待機・歩行・小走り・走行の画像は、同じ寸法の正方形の RGBA PNG（16〜512 px）にそろえます。
全コマで共通の透明な余白を取り除いて縮小するため、コマごとに絵の位置や大きさを変えすぎないようにします。

### 歩行から走行への切り替え

負荷が 2.5% 未満で待機し、4% 以上で動き出します。再生速度の上限は `default` が 24 fps、`stride` が 60 fps です。
実際の描画頻度は Windows のタイマーや処理負荷でも変わります。

`stride` で歩行と走行の枚数が同じ場合、歩行・小走り 5 段階・走行の計 7 段階を使います。
同じ番号のコマで同じ足が前に出るようにすると、段階の切り替え時も動きがつながります。
`jog_frames` を指定できるのはこの構成だけです。省略すると [stride.rs](../crates/natupulse-app/src/stride.rs) が読み込み時に中間の姿勢を生成します。

## 確認方法

1. `cargo xtask check-assets` でマニフェスト、登録情報、画像の形式・寸法、`LICENSE.md` の有無を検査します。
2. 開発版で［設定］→［キャラクター］を開き、追加したパックを選択します。
3. ［動きのプレビュー］の疑似負荷を 0%、10%、30%、60%、100% と変え、待機姿勢、足運び、輪郭のずれを確認します。
4. ［実測に戻す］を押し、実際のタスクバーの大きさと明暗の両方で見え方を確認します。

`cargo xtask gen-placeholder` は棒人間の画像とアプリアイコンを再生成し、既存ファイルを上書きします。
パックを検査するだけなら実行は不要です。
