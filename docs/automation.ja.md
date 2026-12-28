# 自動化と機械可読な計画

[English](automation.md) | [日本語](automation.ja.md)

[README](../README.ja.md) | [インストール](install.ja.md) | [使い方](usage.ja.md) | [自動化](automation.ja.md) | [互換性](compatibility.ja.md)

このガイドでは、パターンファイル・標準入力、JSON出力、保存計画との照合をスクリプトから使う方法を説明します。詳細な連携契約の正本はこのガイドです。READMEには概要と安全上の注意を残します。このファイルを含むソースのリビジョンまたはリリースパッケージに対応します。

## ファイルからパターンを読む

`--patterns-file <PATH>` を指定すると、パターンをファイルから読み込みます。最大256ファイル、合計1 MiBの生データまでです。BOM、改行、空行もバイト数に含みます。空ファイルは読み込み可能で、残りのバイト予算がなくても同じです。同じパスを繰り返し指定した場合もその都度読み込み、指定数・バイト数に加算します。

```sh
remove-except --root work --dry-run --patterns-file keep-list.txt
```

入力ファイルの相対パスはコマンド起動時のカレントディレクトリーを基準に解決し、ファイル内のパターンは処理対象ディレクトリーを基準に解釈します。Windowsの曖昧なdrive-relative path（例: `C:keep.txt`）は拒否します。形式はUTF-8、LFまたはCRLF、先頭BOMは最大1個です。完全な空行は無視し、それ以外の空白や `#` は文字として扱います。不正なUTF-8やNULは行番号付きで拒否します。BOMのないUTF-16でも、バイト列が有効なUTF-8になる場合は検出できません。

入力は通常ファイルである必要があります。通常ファイルを指すシンボリックリンクやWindowsのジャンクションは受け付けます。ディレクトリー、FIFO、Windowsの `NUL`／`CON`、名前付きパイプなどの特殊ファイルは拒否します。Unixでは非ブロッキングで開いてハンドルを検証します。Windowsでも開いたハンドルの種類とメタデータを確認しますが、確認間の入れ替わり、ネットワークファイルシステム、特殊デバイスなどによるopen時の待機は完全には防げず、タイムアウトもありません。

開けない／通常ファイルではない入力、不正なUTF-8、NUL、上限超過は終了コード `2` です。open後の読み取りI/O失敗やハンドル検査失敗は `1` です。

位置引数・ファイル・標準入力のパターンはOR条件です。JSONの配列順は位置引数、コマンドライン順のファイル、標準入力です。計画表示後、パターンファイルの名前または解決先自体が `delete_items` に含まれる場合はstderrに警告します。名前と解決先を別々に確認し、処理対象ディレクトリー外のリンク経由で削除対象内のファイルを読んだ場合も解決先を警告します。警告はファイルを保持せず、削除も止めません。`--force` でも削除される場合があります。ハードリンク、バインドマウント、Windows短縮名、ファイルシステム固有の大文字小文字規則など、別名の検出は保証しません。警告と `--summary` なしのdry-run全件を確認してください。viewer使用時は閲覧後またはキャンセル後、JSON時はJSON objectの後に読込集計と警告を表示します。最初の10パス・警告と省略件数を示し、入力由来の診断文字列はエスケープ前に最大200書記素・512バイトに制限します。

## 標準入力からパターンを読む

`--patterns-from-stdin` では、標準入力を1行1パターンとして読み込みます。

- UTF-8が必要です。不正なUTF-8やNULは行番号付きで終了コード `2` になります。先頭のBOMは1個除去します。BOMなしUTF-16を完全には検出せず、NULのないバイト列は別の有効なUTF-8として解釈される場合があります。
- LF／CRLFを受け付けます。CRを除去するのはCRLFの一部の場合だけです。その他の空白は保持し、改行なし最終行末尾のCRも残します。
- 完全な空行は無視し、空白だけの行はパターンとして扱います。`#` を含めコメント構文はありません。
- 各行はリテラルファイル名ではなく、パスまたはglobとして扱います。`*`、`?`、`[`、`{`、`}`、Ubuntuでの `\` を含む名前は、別項目に一致したり、無効なglobになったりします。glob記号を含むディレクトリー名は中身を保持しません。
- 位置引数・ファイル・標準入力のパターンはOR条件です。最後にパターン、更新日時境界、ファイルサイズ境界のいずれか1つ以上が必要です。
- NUL区切り入力には対応しません。改行を含むファイル名は渡せません。

端末から入力する場合は1行ずつ入力できます。入力待ちと終了方法をstderrに示します。UbuntuではCtrl+D、WindowsではCtrl+Zの後にEnterを押します。

標準入力はパターンで消費するため、確認が必要な場合は制御端末（Windowsは `CONIN$`、Ubuntuは `/dev/tty`）から回答を読みます。端末がなければ何も削除せず終了コード `3` です。`--force` は確認だけを省略するため、先にdry-run全件を確認してください。`--patterns-from-stdin` も内蔵viewerも使わない場合、確認回答は従来どおり標準入力から読み取ります。

Bashの例（Git管理下のファイルと `.git` を保持）:

```bash
git -c core.quotePath=false ls-files | remove-except --dry-run --patterns-from-stdin .git
```

`git ls-files` は `.git` 自体を出力しないため、位置引数 `.git` が必要です。未追跡・ignore対象は削除対象です。管理下の名前に改行、タブ、`"`、`\`、glob記号がない場合に限り、この例をそのまま使用してください。`core.quotePath=false` でもGitは一部の名前を引用し、glob記号は別項目に一致する可能性があります。必ずdry-run全件を確認します。

PowerShellの例:

```powershell
Get-Content -Encoding UTF8 .\keep-list.txt | remove-except --root work --dry-run --patterns-from-stdin '*.md'
```

PowerShellで文字列を渡す場合はUTF-8を使います。Windows PowerShell 5.1の `$OutputEncoding` は既定でASCII、PowerShell 7以降は既定でUTF-8ですが、設定変更の可能性があります。パターン送信とJSON読み取りをUTF-8に揃えるには:

```powershell
$utf8 = [System.Text.UTF8Encoding]::new($false)
$OutputEncoding = $utf8
[Console]::OutputEncoding = $utf8
```

`$OutputEncoding` は外部コマンドへ送信する文字列、`[Console]::OutputEncoding` は外部コマンド出力を文字列として読む際の設定です。

## JSON出力（schema 2）

`--format json` は削除前の計画をJSON object 1個として標準出力に出します。状態ラベル、凡例、色、警告、確認、実行メッセージはobjectに含めず、標準エラーに出します。計画全体をシリアライズしてから出力します。JSONではviewerを使いません。

```json
{
  "schema_version": 2,
  "root": "/home/user/work",
  "direct_match_count": 1,
  "guards": { "require_match": false, "max_delete_items": null },
  "guard_violations": [],
  "selection": {
    "patterns": ["keep.txt"],
    "modified_since": null,
    "modified_before": null,
    "size_at_least": null,
    "size_below": null
  },
  "keep_items": [{ "relative_path": "keep.txt", "type": "file" }],
  "delete_items": [
    { "relative_path": "old", "type": "directory" },
    { "relative_path": "old/a.log", "type": "file" }
  ],
  "delete_roots": [{ "relative_path": "old", "type": "directory" }]
}
```

| フィールド | 契約 |
| --- | --- |
| `schema_version` | JSON形式の版。現在は `2`。 |
| `root` | 正規化した処理対象ディレクトリーの絶対パス。OS本来の表記で、Windowsでは `\\?\` の場合があります。 |
| `direct_match_count` | 全保持条件に直接一致した項目数。0なら処理対象ディレクトリー配下の全項目が削除対象です。 |
| `guards` | 設定。未指定の `require_match` は `false`、`max_delete_items` は `null`。 |
| `guard_violations` | 違反したガード名。違反なしは `[]`。 |
| `selection` | 入力順 `patterns`、UTC秒精度の日時境界、整数バイトのサイズ境界。未指定の境界は `null`。 |
| `keep_items` | 直接一致項目と必要な祖先ディレクトリー。 |
| `delete_items` | 削除対象すべて。 |
| `delete_roots` | 実際の削除処理へ渡す最上位項目。子孫は重複して含めません。 |

各項目は `/` 区切り相対 `relative_path` と、`directory`／`file`／`symlink` の `type` を持ちます。配列は相対パス順です。いずれかのパスがUnicodeとして表せない場合、JSONを出力せず削除もせず終了コード `1` です。サイズ境界はJSON整数です。JavaScript `Number` は `Number.MAX_SAFE_INTEGER`（2^53−1）を超えるすべての整数を正確に表せるとは限らないため、必要なら任意精度整数を使います。

schema 2では `direct_match_count` の意味をすべての保持条件への一致数に一般化しました。schema 1前提の利用側は更新してください。フィールド追加はschema版を変えない場合があり、未知フィールドを許容してください。`guards` と `guard_violations` は常に存在します。公開済みv0.5.1もschema 2ですが、ガードとファイルサイズ境界のフィールドを省略します。[v0.5.1のJSON仕様](https://github.com/tresuke/remove-except/blob/v0.5.1/README.ja.md#json出力)を参照してください。

他の引数・実行時エラーがない場合のガード違反:

| 実行 | ガード違反 |
| --- | --- |
| `--dry-run`（`--force`併用を含む） | 計画と違反を出し、削除しません。違反だけでは正常終了コード `0` を変えません。 |
| 通常実行 | 計画・違反を出し、確認と削除をせず終了コード `3`。違反がなく削除対象があれば確認します。 |
| `--force`（`--dry-run`なし） | 計画・違反を出し、削除せず終了コード `3`。違反がなければ確認なしで削除します。 |

`--summary`、`--layout`、`--sort-by-type` は人向け出力専用でJSONと併用できません（終了コード `2`）。`--pager always` もJSONと併用できません（`2`）。`--verify-plan` の比較結果はviewer終了後に標準エラーへ出し、標準出力は通常の現在計画です。

例:

```bash
remove-except --root work --dry-run --format json '**/*.md' | jq -r '.delete_items[].relative_path'
```

```powershell
$plan = remove-except --root work --dry-run --format json '**/*.md' | ConvertFrom-Json
$plan.delete_items | Where-Object type -eq 'file' | ForEach-Object relative_path
```

## 保存計画を照合する

`--verify-plan <FILE>` は `--dry-run` と併用し、1回だけ指定できます。最大16 MiBのschema 2 JSONを読み、必須キー、型、項目一覧の整合性を検証します。無視対象フィールドの内部も含め、すべての階層のJSON objectで重複キーを拒否します。`selection` の未知キーは拒否し、重複のない未知の最上位・項目フィールドは無視します。不正・欠落は終了コード `2`、open後のハンドル検査・読み取りI/O失敗は `1` です。

保存した `root` は空でなくNULを含まない文字列である必要があります。項目配列はUTF-8バイト順、項目パスは空でない相対パスで、絶対パス、`.`、`..`、空要素、NULを含みません。Windowsでも項目パスは `/` 区切りで、`\` は使えません。UTC日時は範囲内の秒精度canonical `Z` 表記が必要です。日時・サイズ範囲の空・逆転、`size_below: 0` は拒否します。

公開済みv0.5.1の計画はサイズ境界キーがなくても受理します。ガード欄も欠落可能ですが、存在する場合は `guards.require_match` がboolean、`guards.max_delete_items` が非負整数または明示的な `null`、`guard_violations` が文字列配列でなければなりません。

保存計画は比較基準であり、現在の保持条件としては使いません。現在の計画は現在の位置引数、パターンファイル、標準入力、日時・サイズ条件から再作成します。比較するのは `root` フィールド、選択条件、直接一致数、項目の所属・種類・削除ルート所属です。パターンは順序・重複を無視した集合比較です。ガード設定と違反は比較しません。一致は終了コード `0`、差異は `3`、viewerキャンセルも `3`、出力・端末エラーは優先して `1` です。

差異レポートは追加・除外された削除ルート数と、新たに削除対象となる項目の例を最大10件（UTF-8バイト順）示し、省略数を付けます。KEEPからDELETEへの変化、種類変更、現在計画だけにある項目を区別します。

照合結果はviewer終了後に標準エラーへ出ます。標準出力は現在の計画で、JSONもschema 2 object 1個のままです。`--verify-plan` を使わない場合も、正常表示・ガード拒否・viewerキャンセル後に状態通知があります。人向け通知は標準出力、JSON時は標準エラーです。削除前の必須出力に失敗すると終了コード `1` で確認・削除を止めます。削除後の完了通知に失敗した場合も `1` ですが、削除は取り消せません。

計画ファイルの名前と解決先を、パターンファイル警告の後に現在の `delete_items` と照合して警告します。警告はファイルを保持せず、削除も止めません。可能なら処理対象ディレクトリー外に保存します。シェルが先に空にする可能性があるため、`--verify-plan` のファイルへ標準出力をリダイレクトしないでください。

照合はスナップショットやオブジェクト同一性を保証しません。内容、file ID、個々のサイズ・更新日時、照合後の変更は比較対象外です。削除ルート配下に後から追加された項目も再帰削除される場合があります。`type: file` は通常ファイルと特殊ファイルを区別しません。一致しても削除許可とはみなさず、現在の計画を `--summary` なしの `--dry-run` で全件確認してください。

## 終了コード

| コード | 意味 |
| --- | --- |
| `0` | 計画表示、削除完了（削除対象なしを含む）、補完生成、ヘルプ・バージョン表示。 |
| `1` | 実行時エラー。走査・メタデータ、open後の入力読み取り・ハンドル検査、タイムゾーン、削除、非Unicodeパス、viewer・端末・出力・通知、補完出力など。 |
| `2` | 引数、stdin、パターンファイル、照合計画、処理対象ディレクトリー、パターン、日時、サイズの不備。不正な計画、重複JSONキー、16 MiB上限、アクセス不能・通常ファイル以外を含みます。 |
| `3` | 照合差異、閲覧・確認の中止、確認端末なし、通常／force実行での安全ガード拒否により何も削除されなかった場合。 |

dry-runのガード違反だけでは終了コードは変わりません。JSONまたは人向け表示が正常に終われば `0`、viewerキャンセルは `3`、viewer起動・端末エラーは `1` です。

削除失敗時、報告できれば完了・失敗・未着手の最上位削除操作数を示します。これは `delete_roots` の操作数で子孫数ではありません。ディレクトリーの再帰削除で子孫の一部が既に削除されることがあり、それ以前の削除もロールバックされません。
