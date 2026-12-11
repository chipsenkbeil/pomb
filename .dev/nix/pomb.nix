# Builds the tree under test the way homelab builds Pomb. The nixpkgs rev is the
# one homelab's flake.lock pins for nixpkgs, so a build here uses the same
# toolchain and tools as the deployed package.
let
    pkgs = import (fetchTarball {
        url = "https://github.com/NixOS/nixpkgs/archive/d358e68a0233bcdf55ac3ec2fe7c9cf76a471ee5.tar.gz";
    }) { };

    root = ../..;
    skipped = [
        (toString root + "/target")
        (toString root + "/.git")
        (toString root + "/.dev/worktrees")
    ];
in
pkgs.rustPlatform.buildRustPackage {
    pname = "pomb";
    version = (builtins.fromTOML (builtins.readFile ../../Cargo.toml)).package.version;
    src = pkgs.lib.cleanSourceWith {
        src = root;
        filter = path: _type: !(builtins.elem path skipped);
    };
    cargoLock.lockFile = ../../Cargo.lock;
    nativeCheckInputs = [
        pkgs.git
        pkgs.jq
        pkgs.ripgrep
    ];
    meta.mainProgram = "pomb";
}
