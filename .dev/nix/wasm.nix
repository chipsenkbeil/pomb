# Builds web/card-menu to wasm with the nixpkgs rev of pomb.nix, so the toolchain is the same one
# that builds the deployed package. The wasm-bindgen-cli attribute below must name the version
# that web/card-menu/Cargo.lock pins, which dev lint checks.
let
    pkgs = import (fetchTarball {
        url = "https://github.com/NixOS/nixpkgs/archive/d358e68a0233bcdf55ac3ec2fe7c9cf76a471ee5.tar.gz";
    }) { };

    crate = ../../web/card-menu;
in
pkgs.stdenv.mkDerivation {
    pname = "pomb-card-menu-wasm";
    version = (builtins.fromTOML (builtins.readFile (crate + "/Cargo.toml"))).package.version;
    src = pkgs.lib.cleanSourceWith {
        src = crate;
        filter = path: _type: baseNameOf path != "target";
    };
    cargoDeps = pkgs.rustPlatform.importCargoLock { lockFile = crate + "/Cargo.lock"; };
    nativeBuildInputs = [
        pkgs.rustPlatform.cargoSetupHook
        pkgs.cargo
        pkgs.rustc
        pkgs.lld
        pkgs.wasm-bindgen-cli_0_2_129
        pkgs.binaryen
    ];
    CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER = "wasm-ld";
    dontFixup = true;
    buildPhase = ''
        runHook preBuild
        cargo build --release --frozen --target wasm32-unknown-unknown
        wasm-bindgen --target web --no-typescript --out-dir bindgen --out-name card_menu \
            target/wasm32-unknown-unknown/release/card_menu.wasm
        wasm-opt -Oz --strip-debug --strip-producers \
            --enable-bulk-memory --enable-bulk-memory-opt --enable-call-indirect-overlong \
            --enable-multivalue --enable-mutable-globals --enable-nontrapping-float-to-int \
            --enable-reference-types --enable-sign-ext \
            bindgen/card_menu_bg.wasm --output card_menu_bg.wasm
        runHook postBuild
    '';
    installPhase = ''
        runHook preInstall
        mkdir -p $out
        cp bindgen/card_menu.js card_menu_bg.wasm $out/
        runHook postInstall
    '';
}
