function Get-Tool($Id) { Get-Hidden $Id } #-> Get-Hidden
function Get-Hidden($Id) { "hidden $Id" }
Export-ModuleMember -Function Get-Tool #~ Get-Tool
