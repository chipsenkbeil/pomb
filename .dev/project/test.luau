--!strict
local command = require("@dev/command")
local fs = require("@dev/fs")
local os = require("@dev/os")
local testrun = require("@dev/testrun")

type Ctx = {
    ---absolute path of the project root
    root: string,
}

return function(ctx: Ctx, words: { string }): number?
    local root = ctx.root

    -- A run with nextest arguments narrows to Rust tests, so the other suites stay out of it
    if #words > 0 then
        command.say(
            "Skipped the JavaScript and Luau suites. A run with arguments runs nextest only."
        )
        return 0
    end

    -- Run each JavaScript test file against the app script
    local names, message = fs.list(`{root}/tests/js`)
    if not names then
        command.die(message or "Cannot list tests/js.")
    end
    for _, name: string in ipairs(names :: { string }) do
        if name:sub(1, 1) ~= "." and name:match("%.js$") then
            local file = `tests/js/{name}`
            command.say(file)
            local output, code = os.capture(
                { "node", file, "static/app.js" },
                { cwd = root, stderr = "stdout" }
            )
            command.relay(output)
            if code ~= 0 then
                return code
            end
            if not (`\n{output}`):find("\nok\n$") then
                command.die(`{file} exited without printing its ok line.`)
            end
        end
    end

    -- Run every Luau suite of the project
    return testrun.run(root)
end
