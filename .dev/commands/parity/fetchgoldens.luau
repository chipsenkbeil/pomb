--!strict
-- Fill DIR with the goldens a run reads, then run `dev parity run` with POMB_GOLDENS=DIR
local dev_command = require("@dev/command")
local goldens = require("@lib/pomb/goldens")

type Ctx = {
    ---absolute path of the project root
    root: string,
}

type Opts = {
    ---folder to fill
    out: string,
    ---manifest to read, the project's own when nil
    manifest: string?,
}

return dev_command({
    summary = "Fetch the parity goldens from the cards' attachments into a folder",
    long = [[
Put the styles file of each golden the manifest reads under DIR. An entry that names a card gets
its file from that card's attachments, named like the golden's path with the slashes turned into
dashes plus .styles.json. Any other golden, or one the card does not hold, is copied from the
goldens folder (POMB_GOLDENS, else ~/Pictures/chipflow-goldens). Prints one `source path` line per
golden, where source is attachment, folder or missing, and exits 1 when any is missing. Run
`dev parity run` with POMB_GOLDENS=DIR afterwards.]],
    remote = false,
    positional = true,
    flags = {
        {
            name = "out",
            kind = "string",
            required = true,
            help = "Folder to fill with the styles files",
        },
        { name = "manifest", kind = "string", help = "Manifest file to read" },
    },
    run = function(opts: Opts, _: unknown, ctx: Ctx): number
        local file = opts.manifest or (ctx.root .. "/.dev/parity/manifest.json")
        local entries, why = goldens.entries(file)
        if entries == nil then
            dev_command.die(`Cannot read {file}. {why}.`)
        end
        local missing = false

        -- die exits, so entries is set here
        for _, record in ipairs(goldens.fetch(entries :: { goldens.Entry }, opts.out)) do
            dev_command.say(`{record.source} {record.path}`)
            missing = missing or record.source == goldens.Source.MISSING
        end
        return if missing then 1 else 0
    end,
})
