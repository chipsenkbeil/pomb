--!strict
local devos = require("@dev/os")
local fs = require("@dev/fs")
local json = require("@dev/json")

local M = {}

local SUFFIX = ".styles.json"
local DEFAULT_FOLDER = "Pictures/chipflow-goldens"
local NO_ATTACHMENT = "holds no attachment"

export type Source = "attachment" | "folder" | "missing"

---Where a golden's styles file came from.
M.Source = {
    ATTACHMENT = "attachment" :: Source,
    FOLDER = "folder" :: Source,
    MISSING = "missing" :: Source,
}

export type Entry = {
    ---path of the golden under the goldens folder, without the styles suffix
    golden: string?,
    ---card whose attachments hold the golden's styles file
    card: string?,
    ---set when the run skips the entry
    skip: unknown?,
    ---set when the entry has no golden to compare with
    noGolden: unknown?,
    ---comparisons, each of which may borrow the element from another golden through `from`
    comparisons: { { from: string? } }?,
}

export type Record = {
    ---where the golden sits under the output folder, or would sit when it is missing
    path: string,
    ---where the styles file came from
    source: Source,
}

type Manifest = {
    ---entries the manifest holds itself
    entries: { Entry }?,
    ---entry files next to the manifest
    include: { string }?,
}

type Want = {
    ---path of the golden under the goldens folder, without the styles suffix
    golden: string,
    ---card that holds the golden's styles file, when an entry names one
    card: string?,
}

---Resolve the goldens folder, from POMB_GOLDENS or else the default under HOME.
---@return folder the folder a run reads goldens from
function M.folder(): string
    local set = devos.getenv("POMB_GOLDENS")
    if set ~= nil and set ~= "" then
        return set
    end
    return fs.join(devos.getenv("HOME") or "", DEFAULT_FOLDER)
end

local function append(entries: { Entry }, manifest: Manifest)
    for _, entry in ipairs(manifest.entries or {}) do
        entries[#entries + 1] = entry
    end
end

---Read a manifest and the entry files it includes.
---@param file path of the manifest
---@return entries the entries of the manifest, then those of each include
---@return message why a file could not be read, with entries nil
function M.entries(file: string): ({ Entry }?, string?)
    local text, why = fs.read(file)
    if text == nil then
        return nil, why
    end
    local entries: { Entry } = {}

    -- json.decode returns an untyped value
    local manifest = json.decode(text) :: Manifest
    append(entries, manifest)
    for _, include in ipairs(manifest.include or {}) do
        local included, included_why = fs.read(fs.join(fs.dirname(file), include))
        if included == nil then
            return nil, included_why
        end

        -- json.decode returns an untyped value
        append(entries, json.decode(included) :: Manifest)
    end
    return entries, nil
end

---List each golden a run reads once, with the card the entry that owns it names.
---An entry that is skipped or has no golden reads none. A comparison's `from` borrows a golden
---that names no card.
---@param entries manifest entries
---@return wanted goldens in manifest order
function M.wanted(entries: { Entry }): { Want }
    local list: { Want } = {}
    local at: { [string]: number } = {}
    local function add(golden: string, card: string?)
        local index = at[golden]
        if index == nil then
            list[#list + 1] = { golden = golden, card = card }
            at[golden] = #list
        elseif list[index].card == nil then
            list[index].card = card
        end
    end
    for _, entry in ipairs(entries) do
        if entry.skip ~= nil or entry.noGolden ~= nil then
            continue
        end
        if entry.golden ~= nil then
            add(entry.golden, entry.card)
        end
        for _, comparison in ipairs(entry.comparisons or {}) do
            if comparison.from ~= nil then
                add(comparison.from, nil)
            end
        end
    end
    return list
end

---Name the attachment that holds a golden, its whole path with the slashes flattened.
---@param golden path of the golden under the goldens folder
---@return name the attachment's file name
function M.attachment_name(golden: string): string
    return (golden:gsub("/", "-")) .. SUFFIX
end

local function attachment(card: string, golden: string): string?
    local name = M.attachment_name(golden)
    local tmp = assert(fs.mktemp({ prefix = "goldens", dir = true }))
    local errfile = fs.join(tmp, "stderr")
    local _, code = devos.capture(
        { "dev", "board", "download", card, name, "--out", tmp },
        { stderr = errfile }
    )
    local text: string? = nil
    if code == 0 then
        text = fs.read(fs.join(tmp, name))
    else
        local why = fs.read(errfile) or ""
        fs.remove(tmp, { recursive = true })
        if why:find(NO_ATTACHMENT, 1, true) == nil then
            error(`dev board download failed for card {card}: {why}`, 0)
        end
        return nil
    end
    fs.remove(tmp, { recursive = true })
    return text
end

local function place(path: string, text: string)
    assert(fs.mkdir(fs.dirname(path), { parents = true }))
    assert(fs.write(path, text))
end

---Put each golden a manifest reads under `dir`, from its card's attachment when the entry names
---a card that holds the file, else from the goldens folder. A failed download that is not a
---missing attachment raises an error.
---@param entries manifest entries
---@param dir folder to fill, which a run reads as POMB_GOLDENS
---@param folder goldens folder, `folder()` when nil
---@return records one per golden, in manifest order
function M.fetch(entries: { Entry }, dir: string, folder: string?): { Record }
    local root = folder or M.folder()
    local records: { Record } = {}
    for _, want in ipairs(M.wanted(entries)) do
        local file = want.golden .. SUFFIX
        local path = fs.join(dir, file)
        local source = M.Source.MISSING
        local text: string? = nil
        if want.card ~= nil then
            text = attachment(want.card, want.golden)
            if text ~= nil then
                source = M.Source.ATTACHMENT
            end
        end
        if text == nil then
            text = fs.read(fs.join(root, file))
            if text ~= nil then
                source = M.Source.FOLDER
            end
        end
        if text ~= nil then
            place(path, text)
        end
        records[#records + 1] = { path = path, source = source }
    end
    return records
end

return M
