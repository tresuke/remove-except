# Installation

[English](install.md) | [日本語](install.ja.md)

[README](../README.md) | [Installation](install.md) | [Usage](usage.md) | [Automation](automation.md) | [Compatibility](compatibility.md)

This guide follows the current source and may describe features or instructions that differ from older releases. The published `v0.9.0` crate and binary archives do not include the `docs/` guides. Packages built from releases that include these guides contain `docs/` beside the README, so relative guide links work after extraction. `cargo install` installs the executable only and does not place the guides alongside it. For the exact behavior of a release, select its tag on [GitHub Releases](https://github.com/tresuke/remove-except/releases) and read that tag's README.

## Install a published version with Cargo

Check the available versions and Rust requirements on the [remove-except crates.io page](https://crates.io/crates/remove-except). Install Rust 1.88 or later, replace `X.Y.Z` with a published version, and run:

```sh
VERSION=X.Y.Z
cargo install remove-except --version "=$VERSION" --locked
```

## Use a prebuilt binary

Choose a published release from [GitHub Releases](https://github.com/tresuke/remove-except/releases). Prebuilt binaries are available for Windows x64 (MSVC) and Linux x64 (GNU); the older `v0.2.4` release provides source code only. Linux binaries are built in Ubuntu 22.04 and require glibc 2.35 or later. Ubuntu is the supported Linux platform; this glibc requirement alone does not guarantee compatibility with other distributions. macOS, ARM64, and musl binaries are not included. Prebuilt binaries do not require Rust.

Download the archive for your platform and its matching checksum from the selected release's **Assets**. Replace `<TAG>` with the selected published tag, including the leading `v`.

| Platform | Archive | SHA-256 file |
| --- | --- | --- |
| Windows x64 (MSVC) | `remove-except-<TAG>-x86_64-pc-windows-msvc.zip` | `remove-except-<TAG>-x86_64-pc-windows-msvc.zip.sha256` |
| Linux x64 (GNU) | `remove-except-<TAG>-x86_64-unknown-linux-gnu.tar.gz` | `remove-except-<TAG>-x86_64-unknown-linux-gnu.tar.gz.sha256` |

Verify the archive's SHA-256 before extracting or running it. On Windows, compare `Get-FileHash` with the first field in the checksum file, ignoring letter case; do not continue if they differ.

```powershell
$tag = 'vX.Y.Z'
Get-FileHash ".\remove-except-$tag-x86_64-pc-windows-msvc.zip" -Algorithm SHA256
Get-Content ".\remove-except-$tag-x86_64-pc-windows-msvc.zip.sha256"
```

On Ubuntu, place the archive and checksum in the same directory:

```sh
TAG=vX.Y.Z
sha256sum --check "remove-except-${TAG}-x86_64-unknown-linux-gnu.tar.gz.sha256"
```

Verify the archive's GitHub Actions build provenance with GitHub CLI. Replace `<archive-path>` with the downloaded archive's path:

```sh
gh attestation verify <archive-path> --repo tresuke/remove-except --signer-workflow tresuke/remove-except/.github/workflows/prepare-release.yml
```

The attestation is registered with GitHub, not supplied as a separate Release asset. Binaries embed dependency crate names and versions using [`cargo-auditable`](https://github.com/rust-secure-code/cargo-auditable); no separate SBOM file is included. Dependency metadata, a checksum, and an attestation do not guarantee that a binary is safe.

After verification, extract the archive:

```powershell
Expand-Archive -LiteralPath ".\remove-except-$tag-x86_64-pc-windows-msvc.zip" -DestinationPath ".\remove-except-$tag"
```

```sh
tar -xzf "remove-except-${TAG}-x86_64-unknown-linux-gnu.tar.gz"
```

Each archive contains a platform-named directory with `remove-except.exe` (Windows) or `remove-except` (Ubuntu), both READMEs, and both project licenses. Archives from releases that include these guides also contain `docs/`. Add the directory containing the executable to `PATH`, then check `remove-except --version`.

## Install from source

For a published tag, install Rust 1.88 or later, select a release tag, and check that version's Rust requirements:

```sh
TAG=vX.Y.Z
cargo install --git https://github.com/tresuke/remove-except --tag "$TAG" --locked
```

To install the latest default-branch source, omit `--tag`. It may include changes not present in published releases:

```sh
cargo install --git https://github.com/tresuke/remove-except --locked
```

From a repository checkout, run `cargo install --path . --locked` at the repository root. To install the older source-only release, use `--tag v0.2.4`; it does not include stdin patterns, JSON output, exit codes `2` and `3`, whole-line confirmation, the viewer, or the final-confirmation recap.
