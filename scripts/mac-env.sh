# Sourced by the macOS scripts. The app is built with the Rust its egui is pinned to (agents.md, "Toolchain
# constraints"): the default toolchain of a Mac is usually newer, and switching rebuilds every dependency.
if [ -z "${RUSTUP_TOOLCHAIN:-}" ] && command -v rustup > /dev/null && rustup toolchain list | grep -q '^1\.89'; then
  export RUSTUP_TOOLCHAIN=1.89
fi

# Call it before building a program that is given away, with the project's folder. Without it the program names every
# source file it can panic in by its full path, and so the account and the folders of whoever built it.
release_env() {
  local sep=$'\x1f' cargo=${CARGO_HOME:-$HOME/.cargo}
  export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$HOME=/home${sep}--remap-path-prefix=$cargo=/cargo${sep}--remap-path-prefix=$1=/src"
  export CFLAGS="${CFLAGS:-} -ffile-prefix-map=$HOME=/home" CXXFLAGS="${CXXFLAGS:-} -ffile-prefix-map=$HOME=/home"
}
# And this afterwards: fails when the home folder is still in the program.
no_home_in() {
  if LC_ALL=C grep -qaF "$HOME/" "$1"; then
    echo "$1 contains $HOME: not to be given away (strings -a shows where; scripts/mac-env.sh, release_env)" >&2
    return 1
  fi
}
