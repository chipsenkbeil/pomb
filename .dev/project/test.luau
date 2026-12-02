--!strict
local dev_command = require("@dev/command")
local dev_os = require("@dev/os")
local fs = require("@dev/fs")
local testrun = require("@dev/testrun")

type Ctx = {
    ---absolute path of the project root
    root: string,
}

return function(ctx: Ctx, words: { string }): number?
    local root = ctx.root

    -- A run with nextest arguments narrows to Rust tests, so the other suites stay out of it
    if #words > 0 then
        dev_command.say(
            "Skipped the JavaScript and Luau suites. A run with arguments runs nextest only."
        )
        return 0
    end

    -- Run each JavaScript test file against the app script
    local names, message = fs.list(root .. "/tests/js")
    if not names then
        dev_command.die(message or "Cannot list tests/js.")
    end
    for _, name: string in ipairs(names :: { string }) do
        if name:sub(1, 1) ~= "." and name:match("%.js$") then
            local failed = dev_os.run(
                { "node", "tests/js/" .. name, "static/app.js" },
                { cwd = root }
            )
            if failed ~= 0 then
                return failed or 1
            end
        end
    end

    -- Run every Luau suite of the project
    return testrun.run(root)
end
