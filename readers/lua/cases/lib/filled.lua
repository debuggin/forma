local T = {}
function T.a() end
for key, value in pairs({}) do T[key] = value end
return T
