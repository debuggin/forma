local M = {}
local function hidden() return 1 end
function M.open() return hidden() end --> hidden
M.alias = hidden
M.sub = { deep = function() return M.open() end } --> M.open
function M:method() return self.open() end --? open
function M.patched() end
function M.twice() end
M.twice = function() end
return M
