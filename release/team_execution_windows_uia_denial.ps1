# Exact private installed fixture. Four fixed owner-verified UIA invocations and at most one exact refresh-control scroll; no provider/model path.
param([Parameter(Mandatory=$true)][int]$ProductPid,
      [Parameter(Mandatory=$true)][string]$Creation,
      [Parameter(Mandatory=$true)][string]$NativePath,
      [Parameter(Mandatory=$true)][string]$RuntimeVersion,
      [Parameter(Mandatory=$true)][string]$ExpectedBody)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
Set-StrictMode -Version Latest
function Require([bool]$ok,[string]$code){if(-not $ok){throw $code}}
function OutputJson($value){ConvertTo-Json -InputObject $value -Depth 4 -Compress}
$allowed=@('process','window','uia-root','tree','control','control-owner','control-pattern','changed',
            'dialog','dialog-body','dialog-control','dialog-focus','dialog-uncertain','action','denial-readback',
            'control-missing','control-duplicate','control-offscreen','control-disabled','control-root','control-name',
            'control-scroll-pattern','control-scroll-action')
$phase='bootstrap'
$refreshFacts=$null
$lastControlReason='control-missing'
function Stage([string]$name){$script:phase=$name;[Console]::Error.WriteLine('PIXH_UIA_DENIAL_PHASE='+$name)}
Stage 'bootstrap'
trap {
 $reason=$_.Exception.Message
 if($reason -cnotin $allowed){$reason='uia-unavailable'}
 $output=@{status='blocked';reason=$reason;phase=$phase}
 if($phase -ceq 'team-refresh' -and $null -ne $refreshFacts){$output['markers']=$refreshFacts}
 OutputJson $output
 exit 0
}
Stage 'common-load'
. (Join-Path $PSScriptRoot 'team_execution_windows_uia_common.ps1')
# InvokePattern may synchronously block on a native modal. Microsoft documents
# a separate helper thread for this case. No global keyboard/mouse or focus action.
Stage 'compile-helper'
Add-Type -ReferencedAssemblies @([System.Windows.Automation.InvokePattern].Assembly.Location,[System.Windows.Automation.AutomationPattern].Assembly.Location) -TypeDefinition @'
using System;
using System.Threading.Tasks;
using System.Windows.Automation;
public static class PixhFixedInvoke {
 public static Task Start(InvokePattern pattern) {
  if(pattern==null)throw new ArgumentNullException("pattern");
  return Task.Run(()=>pattern.Invoke());
 }
 public static Task StartScroll(ScrollItemPattern pattern) {
  if(pattern==null)throw new ArgumentNullException("pattern");
  return Task.Run(()=>pattern.ScrollIntoView());
 }
}
'@
function ClassName([IntPtr]$h){$s=[Text.StringBuilder]::new(128);[void][PixhReadOnly]::GetClassName($h,$s,$s.Capacity);$s.ToString()}
function WinPid([IntPtr]$h){[uint32]$id=0;[void][PixhReadOnly]::GetWindowThreadProcessId($h,[ref]$id);return [int]$id}
function MainSame([IntPtr]$h,[bool]$enabled){
 Require ((WinPid $h) -eq $ProductPid -and [PixhReadOnly]::IsWindowVisible($h) -and
          [PixhReadOnly]::IsWindowEnabled($h) -eq $enabled -and (Title $h) -ceq 'Pixh' -and
          [PixhReadOnly]::GetWindow($h,4) -eq [IntPtr]::Zero) 'window'
}
function RootSame($root,[IntPtr]$h){
 $actual=[System.Windows.Automation.AutomationElement]::FromHandle($h)
 Require ($null -ne $actual -and $actual.Current.ProcessId -eq $ProductPid -and
          [int64]$actual.Current.NativeWindowHandle -eq $h.ToInt64() -and
          [System.Windows.Automation.Automation]::Compare($actual,$root)) 'uia-root'
}
function ExactControl($root,[IntPtr]$h,[string]$name,$type,[bool]$patternRequired,[bool]$allowOffscreen=$false){
 $rows=Rows;[void](Product $rows);MainSame $h $true;RootSame $root $h
 $condition=[System.Windows.Automation.AndCondition]::new(
    [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty,$name),
    [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,$type))
 $matches=$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,$condition)
 if($matches.Count -eq 0){$script:lastControlReason='control-missing';return $null}
 Require ($matches.Count -eq 1) 'control-duplicate'
 $el=$matches[0]
 $offscreen=$el.Current.IsOffscreen
 if($offscreen -and -not $allowOffscreen){$script:lastControlReason='control-offscreen';return $null}
 if($patternRequired -and -not $el.Current.IsEnabled){$script:lastControlReason='control-disabled';return $null}
 Require ($el.Current.Name -ceq $name -and $el.Current.ControlType -eq $type) 'control-name'
 Require ((UnderRoot $el $root)) 'control-root'
 $id=[int]$el.Current.ProcessId
 $identity=OwnedIdentity $id $rows
 $pattern=$null
 if($patternRequired){Require ($el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern) -and $null -ne $pattern) 'control-pattern'}
 return @{el=$el;id=$id;identity=$identity;pattern=$pattern;offscreen=$offscreen}
}
function WaitControl($root,[IntPtr]$h,[string]$name,$type,[bool]$patternRequired){
 $deadline=[DateTime]::UtcNow.AddSeconds(12)
 do {
  $item=ExactControl $root $h $name $type $patternRequired
  if($null -ne $item){return $item}
  Start-Sleep -Milliseconds 250
 }while([DateTime]::UtcNow -lt $deadline)
 throw $script:lastControlReason
}
function VerifiedPattern($root,[IntPtr]$h,[string]$name){
 $type=[System.Windows.Automation.ControlType]::Button
 $first=WaitControl $root $h $name $type $true
 $second=ExactControl $root $h $name $type $true
 Require ($null -ne $second -and $first.id -eq $second.id -and $first.identity -ceq $second.identity -and
          [System.Windows.Automation.Automation]::Compare($first.el,$second.el)) 'changed'
 return $second.pattern
}
# This exception applies to the fixed Refresh button only. It is a normal
# scroll to the exact item, not an Invoke or permission to use an offscreen item.
function SameControl($first,$second){
 Require ($null -ne $first -and $null -ne $second -and $first.id -eq $second.id -and
          $first.identity -ceq $second.identity -and
          [System.Windows.Automation.Automation]::Compare($first.el,$second.el)) 'changed'
}
function VerifiedRefreshPattern($root,[IntPtr]$h,[string]$name){
 try{return (VerifiedPattern $root $h $name)}
 catch{if($_.Exception.Message -cne 'control-offscreen'){throw}}
 $type=[System.Windows.Automation.ControlType]::Button
 # Offscreen can be inspected here only with all normal name, root, owner,
 # enabled and InvokePattern guards intact; absolutely no offscreen invocation.
 $first=ExactControl $root $h $name $type $true $true
 $second=ExactControl $root $h $name $type $true $true
 SameControl $first $second
 if($second.offscreen){
  $scroll=$null
  Require ($second.el.TryGetCurrentPattern([System.Windows.Automation.ScrollItemPattern]::Pattern,[ref]$scroll) -and
           $null -ne $scroll) 'control-scroll-pattern'
  # One scroll request, bounded like the existing UI actions; no retry/fallback.
  try{
   $scrollTask=[PixhFixedInvoke]::StartScroll($scroll)
   Require ($scrollTask.Wait(10000) -and $scrollTask.Status -eq [Threading.Tasks.TaskStatus]::RanToCompletion) 'control-scroll-action'
  }catch{throw 'control-scroll-action'}
 }
 # Read-only wait, then fresh exact visible + enabled identity and pattern.
 # Replaced controls or provider identities are never invoked.
 $visible=WaitControl $root $h $name $type $true
 SameControl $first $visible
 $final=ExactControl $root $h $name $type $true
 SameControl $visible $final
 return $final.pattern
}
# Read-only failure diagnostics for fixed source-defined semantic Text nodes.
# No generic tree dump or raw accessible names returned; never an action fallback.
function ReadRefreshMarkers($root,[IntPtr]$h){
 $names=@{
  TEAM_HEADING=(-join @([char]0x56E2,[char]0x961F,[char]0x4EFB,[char]0x52A1))
  RUNS_HEADING=(-join @([char]0x56E2,[char]0x961F,[char]0x8FD0,[char]0x884C))
  SETUP_HEADING=(-join @([char]0x539F,[char]0x751F,[char]0x56E2,[char]0x961F,[char]0x8BBE,[char]0x7F6E))
  CONNECTION_NATIVE=(-join @([char]0x539F,[char]0x751F,[char]0x72B6,[char]0x6001,[char]0x5DF2,[char]0x8BFB,[char]0x53D6))
  CONNECTION_UNCONFIRMED=(-join @([char]0x539F,[char]0x751F,[char]0x72B6,[char]0x6001,[char]0x672A,[char]0x786E,[char]0x8BA4))
  CONNECTION_LOCAL=(-join @([char]0x672C,[char]0x5730,[char]0x6A21,[char]0x5F0F))
  SETUP_NEEDS_READ=(-join @([char]0x8BF7,[char]0x8BFB,[char]0x53D6,[char]0x5F53,[char]0x524D,[char]0x539F,[char]0x751F,[char]0x56E2,[char]0x961F,[char]0x8BBE,[char]0x7F6E,[char]0x3002))
  SETUP_BUSY=(-join @([char]0x7B49,[char]0x5F85,[char]0x8BFB,[char]0x53D6,[char]0x539F,[char]0x751F,[char]0x56E2,[char]0x961F,[char]0x8BBE,[char]0x7F6E,[char]0x2026))
  SETUP_INITIAL=(-join @([char]0x5C1A,[char]0x672A,[char]0x8BFB,[char]0x53D6,[char]0x539F,[char]0x751F,[char]0x56E2,[char]0x961F,[char]0x8BBE,[char]0x7F6E,[char]0x3002))
 }
 $facts=@{}
 foreach($key in $names.Keys){$facts[$key]='UNAVAILABLE'}
 try{
  $rows=Rows;[void](Product $rows);MainSame $h $true;RootSame $root $h
  foreach($key in $names.Keys){
   try{
    $condition=[System.Windows.Automation.AndCondition]::new(
     [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty,$names[$key]),
     [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::Text))
    $matches=$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,$condition)
    if($matches.Count -eq 0){$facts[$key]='MISSING';continue}
    if($matches.Count -ne 1){$facts[$key]='DUPLICATE';continue}
    $el=$matches[0]
    if($el.Current.Name -cne $names[$key] -or -not (UnderRoot $el $root)){$facts[$key]='UNOWNED';continue}
    [void](OwnedIdentity ([int]$el.Current.ProcessId) $rows)
    $facts[$key]=if($el.Current.IsOffscreen){'OFFSCREEN'}else{'VISIBLE'}
   }catch { $facts[$key]=if($_.Exception.Message -ceq 'control-owner'){'UNOWNED'}else{'UNAVAILABLE'} }
  }
  $rows2=Rows;[void](Product $rows2);MainSame $h $true;RootSame $root $h
 }catch{foreach($key in $names.Keys){$facts[$key]='UNAVAILABLE'}}
 return $facts
}
function WaitInvocation($task){
 Require ($task.Wait(15000) -and $task.Status -eq [Threading.Tasks.TaskStatus]::RanToCompletion) 'action'
}
function ExactDialog([IntPtr]$h){
 $rows=Rows;[void](Product $rows);MainSame $h $false
 $dialogs=@([PixhReadOnly]::Owned([uint32]$ProductPid)|Where-Object {(ClassName $_) -ceq '#32770' -and [PixhReadOnly]::GetWindow($_,4) -eq $h})
 Require ($dialogs.Count -eq 1) 'dialog'
 $d=$dialogs[0]
 Require ((Title $d) -ceq 'Pixh - Enable native team catalog' -and [PixhReadOnly]::GetForegroundWindow() -eq $d -and
          [PixhReadOnly]::IsWindowEnabled($d) -and (WinPid $d) -eq $ProductPid) 'dialog-focus'
 $uia=[System.Windows.Automation.AutomationElement]::FromHandle($d)
 Require ($null -ne $uia -and $uia.Current.ProcessId -eq $ProductPid -and [int64]$uia.Current.NativeWindowHandle -eq $d.ToInt64() -and
          -not $uia.Current.IsOffscreen) 'dialog'
 $children=$uia.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
 Require ($children.Count -le 64) 'dialog'
 $body=@(foreach($child in $children){
  if($child.Current.ControlType -eq [System.Windows.Automation.ControlType]::Text -and
     $child.Current.ProcessId -eq $ProductPid -and -not $child.Current.IsOffscreen -and (UnderRoot $child $uia)){
   $child.Current.Name.Replace([string][char]13+[char]10,[string][char]10)
  }
 })
 Require (@($body|Where-Object {$_ -ceq $ExpectedBody.Replace([string][char]13+[char]10,[string][char]10)}).Count -eq 1) 'dialog-body'
 $buttons=@{}
 foreach($id in @(6,7,2)){
  $bh=[PixhReadOnly]::GetDlgItem($d,$id)
  Require ($bh -ne [IntPtr]::Zero -and (WinPid $bh) -eq $ProductPid -and [PixhReadOnly]::IsWindowVisible($bh) -and [PixhReadOnly]::IsWindowEnabled($bh)) 'dialog-control'
  $el=[System.Windows.Automation.AutomationElement]::FromHandle($bh)
  Require ($null -ne $el -and $el.Current.ProcessId -eq $ProductPid -and [int64]$el.Current.NativeWindowHandle -eq $bh.ToInt64() -and
           $el.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button -and $el.Current.IsEnabled -and
           -not $el.Current.IsOffscreen -and (UnderRoot $el $uia)) 'dialog-control'
  $buttons[$id]=@{h=$bh;el=$el}
 }
 return @{h=$d;buttons=$buttons}
}
Stage 'startup'
Require ($ExpectedBody.Length -gt 0 -and $ExpectedBody.Length -lt 2048) 'dialog-body'
$deadline=[DateTime]::UtcNow.AddSeconds(12)
do {
 $rows=Rows;[void](Product $rows)
 try{$h=MainWindow;break}catch{if($_.Exception.Message -cne 'window'){throw};Start-Sleep -Milliseconds 300}
}while([DateTime]::UtcNow -lt $deadline)
Require ($null -ne (Get-Variable h -ErrorAction SilentlyContinue)) 'window'
$root=[System.Windows.Automation.AutomationElement]::FromHandle($h)
Require ($null -ne $root -and $root.Current.ProcessId -eq $ProductPid -and [int64]$root.Current.NativeWindowHandle -eq $h.ToInt64() -and
         $root.Current.ControlType -eq [System.Windows.Automation.ControlType]::Window -and -not $root.Current.IsOffscreen) 'uia-root'
$webviews=@(foreach($r in $rows){
 if($r.ExecutablePath -and [IO.Path]::GetFileName($r.ExecutablePath) -ieq 'msedgewebview2.exe'){
  try{$identity=OwnedIdentity ([int]$r.ProcessId) $rows;@{row=$r;identity=$identity}}catch{if($_.Exception.Message -cne 'control-owner'){throw}}
 }
})
Require ($webviews.Count -ge 1 -and $webviews.Count -le 64) 'control-owner'
# Source-defined exact localized names via ASCII Unicode code points, avoiding
# Windows PowerShell 5.1's locale-dependent UTF-8 script decoding.
$team=-join @([char]0x56E2,[char]0x961F,[char]0x4EFB,[char]0x52A1)
$refresh=-join @([char]0x8BFB,[char]0x53D6,[char]0x56E2,[char]0x961F,[char]0x8BBE,[char]0x7F6E)
$enable=-join @([char]0x542F,[char]0x7528,[char]0x539F,[char]0x751F,[char]0x56E2,[char]0x961F,[char]0x76EE,[char]0x5F55)
$denied=-join @([char]0x672A,[char]0x6279,[char]0x51C6,[char]0x542F,[char]0x7528,[char]0x56E2,[char]0x961F,[char]0x76EE,[char]0x5F55,[char]0x3002)
Stage 'team-nav';WaitInvocation ([PixhFixedInvoke]::Start((VerifiedPattern $root $h $team)))
Stage 'team-refresh'
try{$refreshPattern=VerifiedRefreshPattern $root $h $refresh}
catch{
 # No refresh action has been invoked. Preserve original refusal; diagnostics
 # can only inspect fixed markers, never select a different target.
 $original=$_.Exception.Message
 $known=@('control-missing','control-duplicate','control-offscreen','control-disabled','control-root','control-name','control-owner','control-pattern','changed','window','uia-root','process','control-scroll-pattern','control-scroll-action')
 $target=if($original -cin $known){$original}else{'uia-unavailable'}
 [Console]::Error.WriteLine('PIXH_UIA_REFRESH_TARGET='+$target)
 $refreshFacts=ReadRefreshMarkers $root $h
 throw $original
}
WaitInvocation ([PixhFixedInvoke]::Start($refreshPattern))
Stage 'team-enable';$enableTask=[PixhFixedInvoke]::Start((VerifiedPattern $root $h $enable))
Stage 'modal'
$deadline=[DateTime]::UtcNow.AddSeconds(15)
do{
 if($enableTask.IsFaulted -or $enableTask.IsCanceled){throw 'action'}
 if(-not [PixhReadOnly]::IsWindowEnabled($h)){break}
 Start-Sleep -Milliseconds 200
}while([DateTime]::UtcNow -lt $deadline)
$first=ExactDialog $h
$again=ExactDialog $h
Require ($first.h -eq $again.h -and $first.buttons[7].h -eq $again.buttons[7].h -and
         [System.Windows.Automation.Automation]::Compare($first.buttons[7].el,$again.buttons[7].el)) 'dialog-uncertain'
$pattern=$null
Require ($again.buttons[7].el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern,[ref]$pattern) -and $null -ne $pattern) 'dialog-control'
# Only native IDNO 7 may be invoked, never IDYES or generic matching labels.
Stage 'deny';WaitInvocation ([PixhFixedInvoke]::Start($pattern))
WaitInvocation $enableTask
Stage 'readback'
$actual=WaitControl $root $h $denied ([System.Windows.Automation.ControlType]::Text) $false
Require ($null -ne $actual -and [PixhReadOnly]::GetWindow($h,4) -eq [IntPtr]::Zero) 'denial-readback'
$rows2=Rows;[void](Product $rows2)
foreach($wv in $webviews){Require ((OwnedIdentity ([int]$wv.row.ProcessId) $rows2) -ceq $wv.identity) 'changed'}
MainSame $h $true;RootSame $root $h
OutputJson @{status='native-modal-denial-observed';reason='none';phase='complete';modalObserved=$true;noInvoked=$true;denialReadback=$true}
