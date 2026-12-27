local M = {}

function M.each(count)
    return count("bread")
end
function M.pick()
    return os.getenv("PART")
end
function M.read(path)
    return io.open(path)
end

return M
