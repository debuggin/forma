local helper = require("helper")
local shelf = kiosk.shelf

shelf.fill("bread")
helper.each(shelf.count)
kiosk.bell.ring()
kiosk.door.unlock()
kiosk.sign["turn"]()
kiosk.lamp[helper.pick()]("low")
post.stamp()
post.seal()
assert(shelf)

local function tidy(part)
    part.dim(3)
end
tidy(kiosk.lamp)

local jobs = { { "fan", kiosk.fan }, { "radio", kiosk.radio } }
for _, job in ipairs(jobs) do
    local name, part = table.unpack(job)
    part.spin(name)
end

local root = kiosk.platform.root()
local result = kiosk.process.run({ "git", args = { "rev-parse", "--show-toplevel" } })
local top = (result.stdout:gsub("%s+$", ""))
local note = { path = "scripts/helper.lua", kind = "stock", "notes/today.txt" }
for _, one in ipairs(note) do
    helper.read(root .. "/" .. one)
end
helper.read(top .. "/scripts/helper.lua")
helper.read(root .. "/shelves/" .. helper.pick() .. ".txt")
