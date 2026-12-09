#!/usr/bin/env sh
set -eu

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo_root=$(CDPATH= cd -- "$script_dir/.." && pwd)
cd "$repo_root"

package_version="$(
    awk '
        { sub(/\r$/, "") }
        /^\[package\]$/ { in_package = 1; next }
        /^\[/ { if (in_package) exit }
        in_package && /^version = "/ {
            sub(/^version = "/, "")
            sub(/".*$/, "")
            print
            exit
        }
    ' Cargo.toml
)"
if [ -z "$package_version" ]; then
    printf 'Could not read the package version from Cargo.toml\n' >&2
    exit 1
fi

toolchain=${1:-}
run_cargo() {
    if [ -n "$toolchain" ]; then
        cargo "+$toolchain" "$@"
    else
        cargo "$@"
    fi
}

target_dir=${CARGO_TARGET_DIR:-"$repo_root/target"}
case "$target_dir" in
    [A-Za-z]:\\*)
        target_dir=$(printf '%s\n' "$target_dir" | sed 's,\\,/,g')
        ;;
esac
case "$target_dir" in
    /*|[A-Za-z]:/*) ;;
    *) target_dir="$repo_root/$target_dir" ;;
esac

archive="$target_dir/package/remove-except-$package_version.crate"
run_cargo package --locked --allow-dirty
if [ ! -f "$archive" ]; then
    printf 'Cargo package archive not found: %s\n' "$archive" >&2
    exit 1
fi

temporary_root="$(mktemp -d)"
trap 'rm -rf -- "$temporary_root"' 0
tar -xzf "$archive" -C "$temporary_root"

package_root="$temporary_root/remove-except-$package_version"
if [ ! -f "$package_root/Cargo.toml" ]; then
    printf 'Extracted Cargo package is missing its manifest: %s\n' "$package_root" >&2
    exit 1
fi
cp -R "$repo_root/tests" "$package_root/tests"
cat >> "$package_root/Cargo.toml" <<'EOF'

[[test]]
name = "cli"
path = "tests/cli.rs"

[[test]]
name = "library"
path = "tests/library.rs"
EOF

printf 'Running package unit, integration, and documentation tests.\n'
run_cargo test \
    --locked \
    --manifest-path "$package_root/Cargo.toml" \
    -- \
    --nocapture
