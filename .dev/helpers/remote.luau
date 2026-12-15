--!strict
local remote = require("@dev/remote")

local PIPELINES: { [string]: string } = { nixbuild = "nixbuild" }

type Run = {
    ---the command words
    words: { string },
    ---verbosity from 0 to 4
    verbose: number,
}

return function(run: Run): number
    -- The pipeline field is set later, so the literal needs its optional field declared
    local opts: { verbosity: number, pipeline: string? } = { verbosity = run.verbose }
    if #run.words == 1 then
        opts.pipeline = PIPELINES[run.words[1]]
    end

    -- dev declares this parameter from unannotated source
    return remote.ci_runner(run :: any, opts)
end
