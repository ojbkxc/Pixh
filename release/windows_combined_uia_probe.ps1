# Private combined Windows installed UIA probe. Only two local navigation Invokes.
# No consent, typing, focus forcing, project/profile creation, provider or task action.
param([Parameter(Mandatory=$true)][int]$ProductPid,
      [Parameter(Mandatory=$true)][string]$Creation,
      [Parameter(Mandatory=$true)][string]$NativePath,
      [Parameter(Mandatory=$true)][string]$RuntimeVersion)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
Set-StrictMode -Version Latest
function Require([bool]$ok,[string]$code){if(-not $ok){throw $code}}
function OutputJson($value){ConvertTo-Json -InputObject $value -Depth 4 -Compress}
$allowed=@('process','window','uia-root','tree','control','control-owner','control-pattern','changed','action','readback','main-window-missing','main-window-disabled','main-window-ambiguous','additional-owned-window','main-window-unstable','main-window-changed')
$stage='startup'
trap {
 $reason=$_.Exception.Message
 if($reason -cnotin $allowed){$reason='uia-unavailable'}
 OutputJson @{status='blocked';reason=$reason;phase=$stage}
 exit 0
}
. (Join-Path $PSScriptRoot 'team_execution_windows_uia_common.ps1')
$names=@{
 settings=(-join @([char]0x8BBE,[char]0x7F6E))
 security=(-join @([char]0x51ED,[char]0x636E,[char]0x4E0E,[char]0x6743,[char]0x9650))
 heading=(-join @([char]0x672C,[char]0x673A,[char]0x5DE5,[char]0x4F5C,[char]0x53F0,[char]0x5165,[char]0x53E3))
 openModels=(-join @([char]0x6253,[char]0x5F00,[char]0x6A21,[char]0x578B,[char]0x914D,[char]0x7F6E))
 openDiscovery=(-join @([char]0x6253,[char]0x5F00,[char]0x6A21,[char]0x578B,[char]0x5217,[char]0x8868))
 openChat=(-join @([char]0x6253,[char]0x5F00,[char]0x539F,[char]0x751F,[char]0x5DE5,[char]0x4F5C,[char]0x533A,[char]0x5BF9,[char]0x8BDD))
 openTeam=(-join @([char]0x6253,[char]0x5F00,[char]0x56E2,[char]0x961F,[char]0x4EFB,[char]0x52A1))
 openWave=(-join @([char]0x6253,[char]0x5F00,[char]0x5E76,[char]0x53D1,[char]0x4EFB,[char]0x52A1,[char]0x6279,[char]0x6B21))
 openOwned=(-join @([char]0x6253,[char]0x5F00,[char]0x5DF2,[char]0x6709,[char]0x79C1,[char]0x6709,[char]0x9879,[char]0x76EE,[char]0x6587,[char]0x4EF6,[char]0x5939))
 openLinux=(-join @([char]0x6253,[char]0x5F00,[char]0x53D7,[char]0x63A7,[char]0x53EA,[char]0x8BFB,[char]0x9879,[char]0x76EE))
 openMetadata=(-join @([char]0x6253,[char]0x5F00,[char]0x9879,[char]0x76EE,[char]0x76EE,[char]0x5F55,[char]0x4FE1,[char]0x606F))
 openPlugins=(-join @([char]0x6253,[char]0x5F00,[char]0x7B7E,[char]0x540D,[char]0x63D2,[char]0x4EF6,[char]0x7BA1,[char]0x7406))
}
# The common helper checks executable, exact kernel FILETIME, CIM ancestry,
# visible top-level HWND and the registered WebView2 runtime image/version.
# Diagnostics contain only fixed categories, never foreign titles/classes/paths.
function ScanMainWindow {
 $owned=@([PixhReadOnly]::Owned([uint32]$ProductPid))
 $main=@($owned|Where-Object {(Title $_) -ceq 'Pixh' -and [PixhReadOnly]::GetWindow($_,4) -eq [IntPtr]::Zero})
 if($main.Count -eq 0){return @{status='main-window-missing'}}
 if($main.Count -gt 1){return @{status='main-window-ambiguous'}}
 if(-not [PixhReadOnly]::IsWindowEnabled($main[0])){return @{status='main-window-disabled'}}
 if($owned.Count -ne 1){return @{status='additional-owned-window'}}
 return @{status='ready';handle=$main[0]}
}
function CheckedRows($root,[IntPtr]$h){
 $rows=Rows;[void](Product $rows)
 $scan=ScanMainWindow
 Require ($scan.status -ceq 'ready') $scan.status
 Require ($scan.handle -eq $h) 'main-window-changed'
 Require ($null -ne $root -and $root.Current.ProcessId -eq $ProductPid -and [int64]$root.Current.NativeWindowHandle -eq $h.ToInt64() -and $root.Current.ControlType -eq [System.Windows.Automation.ControlType]::Window -and -not $root.Current.IsOffscreen) 'uia-root'
 # Any additional visible same-process top-level HWND could be a modal.
 # Retain the exact singleton rule before every read or navigation.
 $actual=[System.Windows.Automation.AutomationElement]::FromHandle($h)
 Require ($null -ne $actual -and [System.Windows.Automation.Automation]::Compare($actual,$root)) 'uia-root'
 return ,$rows
}
function Named($root,[string]$name,$type){
 $cond=[System.Windows.Automation.AndCondition]::new(
  [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty,$name),
  [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,$type))
 return ,$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,$cond)
}
function CheckedNode($el,$root,$rows,[string]$name,[bool]$visible){
 Require ($null -ne $el -and $el.Current.Name -ceq $name -and (UnderRoot $el $root) -and (-not $visible -or -not $el.Current.IsOffscreen)) 'control'
 return (OwnedIdentity ([int]$el.Current.ProcessId) $rows)
}
function NavigateOnce($root,[IntPtr]$h,[string]$name){
 $deadline=[DateTime]::UtcNow.AddSeconds(10)
 do {
  $rows=CheckedRows $root $h
  $matches=Named $root $name ([System.Windows.Automation.ControlType]::Button)
  Require ($matches.Count -le 1) 'control'
  if($matches.Count -eq 1){break}
  Start-Sleep -Milliseconds 200
 }while([DateTime]::UtcNow -lt $deadline)
 Require ($matches.Count -eq 1) 'control'
 $el=$matches[0];$stamp=CheckedNode $el $root $rows $name $true
 Require ($el.Current.IsEnabled) 'control'
 $pattern=$null
 Require ($el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern) -and $null -ne $pattern) 'control-pattern'
 $rows2=CheckedRows $root $h
 Require ((CheckedNode $el $root $rows2 $name $true) -ceq $stamp -and $el.Current.IsEnabled) 'changed'
 # At most one invoke for each exact local navigation control. Never retry it.
 $pattern.Invoke()
 [void](CheckedRows $root $h)
}
# Cold startup can briefly expose additional owned windows. Observe only;
# accept nothing until two consecutive exact singleton samples agree.
# Once a navigation action is attempted, this settle loop is never reused.
$deadline=[DateTime]::UtcNow.AddSeconds(12)
$first=[IntPtr]::Zero;$h=[IntPtr]::Zero;$lastReason='main-window-missing'
do {
 $rows=Rows;[void](Product $rows)
 $scan=ScanMainWindow
 if($scan.status -ceq 'ready'){
  if($first -ne [IntPtr]::Zero -and $scan.handle -eq $first){$h=$scan.handle;break}
  $first=$scan.handle;$lastReason='main-window-unstable'
 }else{$first=[IntPtr]::Zero;$lastReason=$scan.status}
 Start-Sleep -Milliseconds 300
}while([DateTime]::UtcNow -lt $deadline)
Require ($h -ne [IntPtr]::Zero) $lastReason
$root=[System.Windows.Automation.AutomationElement]::FromHandle($h)
$rows=CheckedRows $root $h
# Require actual WebView2 descendant before reading renderer controls.
$webviews=@(foreach($r in $rows){
 if($r.ExecutablePath -and [IO.Path]::GetFileName($r.ExecutablePath) -ieq 'msedgewebview2.exe'){
  try{$identity=OwnedIdentity ([int]$r.ProcessId) $rows;@{pid=[int]$r.ProcessId;identity=$identity}}catch{if($_.Exception.Message -cne 'control-owner'){throw}}
 }
})
Require ($webviews.Count -ge 1 -and $webviews.Count -le 64) 'control-owner'
$stage='settings'
NavigateOnce $root $h $names.settings
# Only exact visible local filter is ever invoked. No scrolling or focus forcing.
$stage='security'
NavigateOnce $root $h $names.security
$stage='readback'
$rows=CheckedRows $root $h
$expected=@('openModels','openDiscovery','openChat','openTeam')
$forbidden=@('openWave','openOwned','openLinux','openMetadata','openPlugins')
$button=[System.Windows.Automation.ControlType]::Button
# Fresh unconfigured profile: actor does not support wave yet, and there must
# not be a pre-provisioned protected area. No positive project/wave claim.
# Exposed UIA descendants can be offscreen due to viewport; receipt says
# accessible navigation exposure, not all buttons concurrently visible.
$all=$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
Require ($all.Count -ge 1 -and $all.Count -le 1024) 'tree'
$heading=@(foreach($n in $all){if($n.Current.Name -ceq $names.heading){$n}})
Require ($heading.Count -eq 1) 'readback'
[void](CheckedNode $heading[0] $root $rows $names.heading $false)
$facts=@{}
foreach($key in $expected){
 $matches=Named $root $names[$key] $button
 Require ($matches.Count -eq 1 -and $matches[0].Current.IsEnabled) 'readback'
 $facts[$key]=@{el=$matches[0];stamp=(CheckedNode $matches[0] $root $rows $names[$key] $false)}
}
foreach($key in $forbidden){$matches=Named $root $names[$key] $button;Require ($matches.Count -eq 0) 'readback'}
$rows2=CheckedRows $root $h
foreach($wv in $webviews){Require ((OwnedIdentity $wv.pid $rows2) -ceq $wv.identity) 'changed'}
foreach($key in $expected){
 $matches=Named $root $names[$key] $button
 Require ($matches.Count -eq 1 -and [System.Windows.Automation.Automation]::Compare($matches[0],$facts[$key].el) -and (CheckedNode $matches[0] $root $rows2 $names[$key] $false) -ceq $facts[$key].stamp -and $matches[0].Current.IsEnabled) 'changed'
}
foreach($key in $forbidden){$matches=Named $root $names[$key] $button;Require ($matches.Count -eq 0) 'changed'}
OutputJson @{status='combined-navigation-observed';reason='none';phase='complete';settingsInvoked=$true;securityFilterInvoked=$true;expectedNavigation=@('models','discovery','chat','team');unexpectedNavigationAbsent=$true}
