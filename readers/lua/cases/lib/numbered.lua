local T = {}
function T.a() end
T[1] = 5
T[#T + 1] = 6
return T
