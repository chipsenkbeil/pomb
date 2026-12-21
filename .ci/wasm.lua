-- Build the card menu wasm with the pinned nixpkgs, sandboxed, run only when named since there is no on table

return {
    name = "wasm",
    jobs = {
        wasm = {
            title = "Nix wasm build",
            matrix = { { target = "archlinux-base", vm = true, shape = "large" } },
            run = function()
                ci.sh(
                    'chown -R runner "$PWD" && runuser -u runner -- dev wasmbuild',
                    { title = "Run wasm build" }
                )
                ci.artifact("card_menu.js")
                ci.artifact("card_menu_bg.wasm")
            end,
        },
    },
}
