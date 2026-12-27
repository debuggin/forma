-- Behind each line stands what is called in it: after --> what is settled, after --? what is not.
local shapes = require("shapes")
local late
local function shadow() end
do local shadow = function() end; shadow() end --> shadow
shadow() --> shadow
shapes.open() --> M.open
shapes.alias() --> hidden
shapes.sub.deep() --> M.sub.deep
shapes:method() --> M:method
shapes.patched = function() end
shapes.patched() --? patched
shapes.twice() --? twice
require("filled").a() --? a
require("numbered").a() --> T.a
require("same").only() --? only
require("nowhere").x() --? x
late = function() end
late() --> late
local two = shadow
if shapes then two = late end
two() --? two
local function again(n) if n > 0 then again(n - 1) end end --> again
for _, f in ipairs({ shadow }) do f() end --? f
pcall(shadow)
local function outer(shadow) shadow() end --? shadow
repeat local r = shadow until r() --> shadow
print(("x"):rep(2), shapes["open"]()) --> M.open --? rep
print("--[[", '--[[ no comment', "a\"--[[b", "\n--[[c") shadow() --> shadow
f"text" shadow{} --> shadow
local ok = setmetatable({ go = shadow }, {}); ok.go() --> shadow
outer(function() shadow() end) --> outer, shadow
