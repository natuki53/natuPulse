# キャラクター素材の取り扱い

[開発資料一覧](../CONTRIBUTING.md) · [パック形式](CHARACTER_FORMAT.md) · [リリース手順](RELEASING.md)

アバターの利用条件は各作者が定めています。natuPulse の登録情報は、このプロジェクトが素材を同梱できるかを確認するための記録です。
アプリの［アバターのクレジット・利用規約］には、クレジットと各作者の規約へのリンクを表示します。

## 公開するものと手元に置くもの

| 場所 | 用途 |
|---|---|
| [registry.json](../assets/characters/registry.json) | 公開用の登録情報。配布するパックのクレジットや規約の参照先を記載 |
| `assets/characters/registry.local.json` | 任意のローカルファイル。確認中の `pending` エントリー専用。Git 管理外 |
| [placeholder/](../assets/characters/placeholder/) | natuPulse オリジナルの棒人間。利用条件はパック内の [LICENSE.md](../assets/characters/placeholder/LICENSE.md) を参照 |
| [milfy/](../assets/characters/milfy/) | ミルフィの二次創作イラスト。規約 v1.00 の R・U に基づき同梱。クレジットと条件は [LICENSE.md](../assets/characters/milfy/LICENSE.md) を参照 |
| `assets/characters/<id>/` | 個別のパック。新しいディレクトリは既定で Git の対象外 |

開発ビルドと素材検査では、ローカルファイルがあれば公開用の登録に追加して読み込みます。同じ ID を両方に登録することはできません。
リリース版のアプリは公開用ファイルだけを読みます。

**公開リポジトリに含める範囲と、アプリに同梱する範囲を別々に確認してください。**
`cargo xtask stage` は配布物を選別します。Git の追跡対象は `git status` と `git diff --cached --name-only` で確認します。
`.gitignore` を変更しても、すでに追跡しているファイルは残ります。

## 素材を追加する

1. 二次創作、画像の公開、ソースリポジトリでの再配布、アプリへの同梱、収益化に関する条件を確認します。判断できない場合は公開前に権利者へ問い合わせます。
2. 手元で確認する場合は `registry.local.json` に `pending` で登録します。構造は公開用ファイルと同じく `format_version` と `entries` です。アバターの元データ、第三者の原画、許諾メールなどはリポジトリの外で保管します。
3. [パック形式](CHARACTER_FORMAT.md)に従い、使用する画像、`manifest.json`、利用条件とクレジットを記した `LICENSE.md` を用意します。
4. 公開と同梱の条件を確認できたら、登録を `registry.json` に移して `approved` にし、[.gitignore](../.gitignore) の公開対象にそのパックを追加します。`evidence` には公開できる条項や記録の識別子を使い、連絡先や非公開の URL を書かないでください。
5. `cargo xtask check-assets` と [配布物の確認](RELEASING.md)を行います。

**リリースごとに、同梱するアバターの規約と権利者の告知を確認し直し、`terms_version` と `terms_checked_on` を更新してください。** 権利者が利用の終了を告知した場合は同梱をやめます。

## 配布判定

[判定コード](../crates/natupulse-core/src/rights.rs)は、`approved` のエントリーについて次の項目を検査します。

| 対象 | 必要な記録 |
|---|---|
| すべての素材 | `bundling_permission` は `granted`。`derivative_permission` は `granted`、`allowed`、`conditional` のいずれか |
| すべての素材 | `evidence`（確認記録）、`credit`（クレジット）、`illustrator`（イラスト制作者） |
| 第三者の素材 | `original_author`、`terms`（ラベルと HTTPS URL）、`terms_version`、`terms_checked_on`（YYYY-MM-DD）、`commercial_and_donation_terms` |

`self_owned` は自作素材の区分です。`pending` は確認中、`rejected` は同梱不可、`retired` は配布終了を示します。
`rejected` や `retired` のパックを素材ディレクトリに残すと検査が失敗します。配布を終了するときは対象のパックも公開対象から外してください。

検査で確認できるのは登録内容とファイルの整合性です。規約の内容や許諾の範囲は、記録を更新する際に原文で確認してください。
