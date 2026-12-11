-- Build the tree with the pinned nixpkgs, sandboxed, run only when named since there is no on table
-- Keep the nix arguments in step with the local build command's

return {
    name = "nixbuild",
    jobs = {
        nixbuild = {
            name = "Nix build",
            matrix = { { target = "archlinux-base", vm = true, shape = "large" } },
            run = function()
                ci.sh(
                    "nix build --impure --no-link --option sandbox true"
                        .. " --option sandbox-fallback false --file .dev/nix/pomb.nix",
                    { name = "Run nix build" }
                )
            end,
        },
    },
}
