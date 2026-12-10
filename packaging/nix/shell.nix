# A shell for working on pcbridge from a checkout on NixOS: the checkout's
# .venv, the native helper's build and the test suites.
#
#   nix-shell packaging/nix/shell.nix --run ./install.sh
#   nix-shell packaging/nix/shell.nix --run scripts/build-native.sh
#
# Users install the release instead (install.sh builds packaging/nix/package.nix).
{ pkgs ? import <nixpkgs> { } }:
pkgs.mkShell {
  packages = with pkgs; [
    python3
    # The native helper: cargo, PipeWire's headers through pkg-config, and
    # libclang for the pipewire crate's bindgen (the hook sets LIBCLANG_PATH
    # and the C headers bindgen needs).
    cargo rustc clippy rustfmt pkg-config pipewire rustPlatform.bindgenHook
    # What pcbridge and its tests run.
    tmux util-linux libnotify wl-clipboard xclip tesseract gtk3 glib binutils git
  ];
  # The .venv takes PyPI's manylinux wheels, which look for these libraries
  # where other distributions keep them; NixOS has none there without nix-ld.
  LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath [ pkgs.stdenv.cc.cc.lib pkgs.zlib pkgs.pipewire ];
}
