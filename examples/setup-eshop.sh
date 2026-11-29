#!/usr/bin/env bash
#
# Set up the reference codebase (ADR 0015): eShopOnWeb (MIT), cloned into
# scratch/eshop (git-ignored, never vendored) at the commit Concede was validated
# against, with the Claude Code hook + MCP config wired in.
#
# Usage: examples/setup-eshop.sh

set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
dest="$repo_root/scratch/eshop"
url="https://github.com/dotnet-architecture/eShopOnWeb.git"
# The commit ADR 0016's numbers were measured on.
commit="4da8212"

echo "==> Building the concede binary"
cargo build -p concede-cli --quiet --manifest-path "$repo_root/Cargo.toml"
bin_dir="$repo_root/target/debug"

if [ -e "$dest" ]; then
  echo "error: $dest already exists; remove it to set it up again" >&2
  exit 1
fi

echo "==> Cloning eShopOnWeb into scratch/eshop"
git clone --quiet "$url" "$dest"
git -C "$dest" checkout --quiet "$commit"
git -C "$dest" switch --quiet -c concede-demo

# Wire in the Claude Code hook + MCP config (dotfiles included).
cp -R "$repo_root/examples/claude-code/." "$dest/"
git -C "$dest" add -A
git -C "$dest" -c user.name="Concede Demo" -c user.email="demo@example.com" \
  -c commit.gpgsign=false commit --quiet -m "Concede capture setup"

cat <<EOF

Reference codebase ready: scratch/eshop

Check the map and edges:

  cargo run -p concede-cli -- --repo scratch/eshop map | head -40
  cargo run -p concede-cli -- --repo scratch/eshop uses OrderService
  cargo run -p concede-app -- scratch/eshop

Record real agent stories (concede must be on PATH for the hook and MCP server):

  cd "$dest"
  export PATH="$bin_dir:\$PATH"
  claude        # accept the trust prompt the first time, then give it a feature

Afterwards: concede stories   (each feature should be its own intent story)
EOF
