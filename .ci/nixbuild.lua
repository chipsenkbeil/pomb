-- Build the tree with the pinned nixpkgs, sandboxed, run only when named since there is no on table

return {
    name = "nixbuild",
    jobs = {
        nixbuild = {
            name = "Nix build",
            matrix = { { target = "archlinux-base", vm = true, shape = "large" } },
            run = function()
                ci.sh(
                    'chown -R runner "$PWD" && runuser -u runner -- dev nixbuild',
                    { name = "Run nix build" }
                )
            end,
        },
    },
}
