# Read-only installed application UI Automation exposure probe. No input actions.
param([Parameter(Mandatory=$true)][int]$ProductPid,
      [Parameter(Mandatory=$true)][string]$Creation,
      [Parameter(Mandatory=$true)][string]$NativePath,
      [Parameter(Mandatory=$true)][string]$RuntimeVersion)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
Set-StrictMode -Version Latest
function Require([bool]$ok,[string]$code){if(-not $ok){throw $code}}
function OutputJson($value){ConvertTo-Json -InputObject $value -Depth 4 -Compress}
$allowed=@('process','window','uia-root','tree','control','control-owner','control-pattern','changed')
trap {
 $reason=$_.Exception.Message
 if($reason -cnotin $allowed){$reason='uia-unavailable'}
 OutputJson @{status='blocked';reason=$reason}
 exit 0
}
. (Join-Path $PSScriptRoot 'team_execution_windows_uia_common.ps1')
$deadline=[DateTime]::UtcNow.AddSeconds(12)
do {
 $rows=Rows;[void](Product $rows)
 try{$h=MainWindow;break}catch{if($_.Exception.Message -cne 'window'){throw};Start-Sleep -Milliseconds 300}
}while([DateTime]::UtcNow -lt $deadline)
Require ($null -ne (Get-Variable h -ErrorAction SilentlyContinue)) 'window'
$root=[System.Windows.Automation.AutomationElement]::FromHandle($h)
Require ($null -ne $root -and $root.Current.ProcessId -eq $ProductPid -and [int64]$root.Current.NativeWindowHandle -eq $h.ToInt64() -and $root.Current.ControlType -eq [System.Windows.Automation.ControlType]::Window -and -not $root.Current.IsOffscreen) 'uia-root'
$identities=@{}
$names=@((-join @([char]0x56E2,[char]0x961F,[char]0x4EFB,[char]0x52A1)),(-join @([char]0x8BBE,[char]0x7F6E)))
foreach($name in $names){
 $condition=[System.Windows.Automation.AndCondition]::new(
    [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty,$name),
    [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Button))
 $matches=$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,$condition)
 Require ($matches.Count -eq 1) 'control'
 $el=$matches[0]
 Require (-not $el.Current.IsOffscreen -and $el.Current.IsEnabled -and $el.Current.Name -ceq $name -and (UnderRoot $el $root)) 'control'
 $id=[int]$el.Current.ProcessId
 $stamp=OwnedIdentity $id $rows
 $pattern=$null
 Require ($el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern) -and $null -ne $pattern) 'control-pattern'
 # Observe availability only: NEVER invoke the pattern or change focus.
 $identities[$name]=@($el,$id,$stamp)
}
# At least one same tree WebView2 process, even if UIA reports host PID.
$webviews=@(foreach($r in $rows){
 if($r.ExecutablePath -and [IO.Path]::GetFileName($r.ExecutablePath) -ieq 'msedgewebview2.exe'){
  try{$identity=OwnedIdentity ([int]$r.ProcessId) $rows;@{row=$r;identity=$identity}}catch{if($_.Exception.Message -cne 'control-owner'){throw}}
 }
})
Require ($webviews.Count -ge 1 -and $webviews.Count -le 64) 'control-owner'
$rows2=Rows;[void](Product $rows2)
foreach($wv in $webviews){
 Require ((OwnedIdentity ([int]$wv.row.ProcessId) $rows2) -ceq $wv.identity) 'changed'
}
Require ((MainWindow) -eq $h) 'changed'
foreach($name in $names){
 $item=$identities[$name];$el=$item[0]
 Require ($el.Current.ProcessId -eq $item[1] -and $el.Current.Name -ceq $name -and -not $el.Current.IsOffscreen -and $el.Current.IsEnabled -and (UnderRoot $el $root) -and (OwnedIdentity $item[1] $rows2) -ceq $item[2]) 'changed'
}
OutputJson @{status='read-only-uia-exposure-observed';reason='none'}
