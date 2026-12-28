# インストール

[English](install.md) | [日本語](install.ja.md)

[README](../README.ja.md) | [インストール](install.ja.md) | [使い方](usage.ja.md) | [自動化](automation.ja.md) | [互換性](compatibility.ja.md)

このガイドは現在のソースに基づき、古い公開版とは機能や手順が異なる場合があります。公開済み `v0.9.0` のcrateとバイナリーアーカイブには `docs/` のガイドは含まれません。これらのガイドを含むリリースから作成したパッケージでは、READMEと同じ階層に `docs/` が入り、展開後は相対リンクから参照できます。`cargo install` が配置するのは実行ファイルだけで、ガイドは実行ファイルの隣には入りません。リリース版の正確な動作は、[GitHub Releases](https://github.com/tresuke/remove-except/releases) でタグを選び、そのタグのREADMEを参照してください。

## 公開版をCargoでインストールする

[remove-except の crates.io ページ](https://crates.io/crates/remove-except)で公開済みの版とRust要件を確認します。Rust 1.88以降を用意し、`X.Y.Z` を公開済みの版に置き換えて実行します。

```sh
VERSION=X.Y.Z
cargo install remove-except --version "=$VERSION" --locked
```

## ビルド済みバイナリーを使う

[GitHub Releases](https://github.com/tresuke/remove-except/releases) から公開済みのリリースを選びます。ビルド済みバイナリーはWindows x64（MSVC）とLinux x64（GNU）向けに提供されます。以前の `v0.2.4` はソースコードのみです。Linux版はUbuntu 22.04内でビルドし、glibc 2.35以降が必要です。サポート対象のLinux環境はUbuntuであり、このglibc要件だけで他のディストリビューションとの互換性を保証するものではありません。macOS、ARM64、musl向けバイナリーは含まれません。ビルド済みバイナリーにRustは不要です。

選んだリリースの **Assets** から、対象のアーカイブと対応するチェックサムを取得します。`<TAG>` は `v` を含む公開済みタグに置き換えます。

| 対象 | アーカイブ | SHA-256 ファイル |
| --- | --- | --- |
| Windows x64（MSVC） | `remove-except-<TAG>-x86_64-pc-windows-msvc.zip` | `remove-except-<TAG>-x86_64-pc-windows-msvc.zip.sha256` |
| Linux x64（GNU） | `remove-except-<TAG>-x86_64-unknown-linux-gnu.tar.gz` | `remove-except-<TAG>-x86_64-unknown-linux-gnu.tar.gz.sha256` |

展開・実行前にアーカイブのSHA-256を検証してください。Windowsでは `Get-FileHash` の値とチェックサムファイルの先頭の値を、大文字・小文字を区別せず比較します。一致しない場合は先へ進まないでください。

```powershell
$tag = 'vX.Y.Z'
Get-FileHash ".\remove-except-$tag-x86_64-pc-windows-msvc.zip" -Algorithm SHA256
Get-Content ".\remove-except-$tag-x86_64-pc-windows-msvc.zip.sha256"
```

Ubuntuではアーカイブとチェックサムを同じディレクトリーに置いて実行します。

```sh
TAG=vX.Y.Z
sha256sum --check "remove-except-${TAG}-x86_64-unknown-linux-gnu.tar.gz.sha256"
```

GitHub CLIでGitHub Actionsのビルド来歴証明も検証します。`<archive-path>` は取得したアーカイブのパスに置き換えます。

```sh
gh attestation verify <archive-path> --repo tresuke/remove-except --signer-workflow tresuke/remove-except/.github/workflows/prepare-release.yml
```

来歴証明はGitHubに登録され、Releaseアセットとしては添付されません。バイナリーには [`cargo-auditable`](https://github.com/rust-secure-code/cargo-auditable) を使って依存crateの名前とバージョンを埋め込みます。独立したSBOMファイルは含まれません。依存情報、チェックサム、来歴証明は、いずれもバイナリーの安全性を保証するものではありません。

検証後、アーカイブを展開します。

```powershell
Expand-Archive -LiteralPath ".\remove-except-$tag-x86_64-pc-windows-msvc.zip" -DestinationPath ".\remove-except-$tag"
```

```sh
tar -xzf "remove-except-${TAG}-x86_64-unknown-linux-gnu.tar.gz"
```

各アーカイブには、対象プラットフォーム名のディレクトリーと、その中に `remove-except.exe`（Windows）または `remove-except`（Ubuntu）、両README、両プロジェクトライセンスが含まれます。これらのガイドを含むリリースのアーカイブには `docs/` も入ります。実行ファイルのあるディレクトリーを `PATH` に追加し、`remove-except --version` で確認してください。

## ソースからインストールする

公開タグを使う場合はRust 1.88以降を用意し、リリースタグを選んで、その版のRust要件も確認してください。

```sh
TAG=vX.Y.Z
cargo install --git https://github.com/tresuke/remove-except --tag "$TAG" --locked
```

既定ブランチの最新ソースからインストールする場合は `--tag` を省略します。公開版にない変更が含まれる場合があります。

```sh
cargo install --git https://github.com/tresuke/remove-except --locked
```

リポジトリーのcheckoutからは、ルートディレクトリーで `cargo install --path . --locked` を実行します。以前のソースのみのリリースを使う場合は `--tag v0.2.4` を指定してください。この版にはstdinパターン、JSON出力、終了コード `2` と `3`、1行単位の確認、ビューアー、最終確認前の要点再掲は含まれません。
