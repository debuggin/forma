# Behind `#->` stands what a line calls, behind `#~` what it only names, behind `#?` what is not settled.
param([string]$Which = 'one')
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
. "$PSScriptRoot\lib\say.ps1"
. (Join-Path $here 'lib/more.ps1')
Import-Module (Join-Path $PSScriptRoot 'lib\tools.psm1') -Force
Import-Module "$PSScriptRoot/lib/kit/kit.psd1"
function script:Get-Thing([string]$Name, [int]$Size = 1MB) { say-it $Name } #-> Say-It
filter Pass { Say-It $_ } #-> Say-It
get-thing a #-> Get-Thing
& Get-Thing b #-> Get-Thing
& 'Get-Thing' c #-> Get-Thing
$x = Get-Thing d | ForEach-Object { Pass } #-> Get-Thing, Pass
"text $(Get-Thing e) Pass" #-> Get-Thing
if (Get-Thing f) { Pass } else { Say-More } #-> Get-Thing, Pass, Say-More
Get-Tool 1 #-> Get-Tool
Get-Hidden 1
Get-Kit #-> Get-Kit
$command = 'Get-Thing'
& $command g #? & $command, Get-Thing
& "Get-$Which" h #? & "Get-$Which", Get-Thing, Get-Tool, Get-Kit
Invoke-Expression "Get-Thing $Which" #? Invoke-Expression, Get-Thing
Set-Alias thing Get-Thing #~ Get-Thing
thing i #? thing
function Invoke-It($Action, $Value) { & $Action $Value } #? & $Action
Invoke-It 'Say-It' j #-> Invoke-It #~ Say-It
Invoke-It -Action 'Say-It' -Value k #-> Invoke-It #? Say-It
$held = ${function:Pass} #~ Pass
& { function Inner { 1 }; Inner } #-> Inner
Inner
Start-Job { Get-Thing l } | Out-Null
Invoke-Command -ScriptBlock { Get-Thing m } #-> Get-Thing
class Shape {
    [int] Area() { return 0 }
    static [Shape] Made() { return [Square]::new(2) } #-> Square.Square
    [string] Told() { return "$($this.Area())" } #? Area
}
class Square : Shape {
    [int]$Side
    Square([int]$side) { $this.Side = $side }
    [int] Area() { return $this.Twice() } #-> Square.Twice
    [int] Twice() { return $this.Side * 2 }
}
$square = [Square]::new(3) #-> Square.Square
$square.Twice() #-> Square.Twice
$square.Told() #-> Shape.Told
[Shape]::Made().Area() #-> Shape.Made #? Area
$other = Get-Date
$other.Twice() #? Twice
./lib/say.ps1
