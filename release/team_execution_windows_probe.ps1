# Source-only Windows native ownership/denial preflight. Fixed actions only.
param(
 [Parameter(Mandatory=$true)][ValidateSet('tool','runtime','port','stamp','facts','main','dialog','deny','close')][string]$Action,
 [string]$DriverPath='', [int]$RootPid=0, [int]$ProductPid=0,
 [UInt64]$Main=0, [UInt64]$Dialog=0, [string]$Creation='', [string]$ExpectedBody=''
)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
Set-StrictMode -Version Latest
function Require([bool]$Ok,[string]$Code) { if(-not $Ok){throw $Code} }
function OutputJson($Value) { ConvertTo-Json -Compress -Depth 7 -InputObject $Value }
trap {
 $code=$_.Exception.Message
 if($code -cnotmatch '^win-team-[a-z0-9-]{1,74}$'){$code='win-team-native-probe'}
 OutputJson @{refused=$code}
 exit 1
}
if($Action -in @('tool','runtime')) {
 $name=if($Action -eq 'tool'){'msedgedriver.exe'}else{'msedgewebview2.exe'}
 Require ([IO.Path]::IsPathRooted($DriverPath) -and [IO.Path]::GetFileName($DriverPath) -ieq $name) 'win-team-driver-path'
 $sig=Get-AuthenticodeSignature -LiteralPath $DriverPath
 $item=Get-Item -LiteralPath $DriverPath
 $signer=$sig.SignerCertificate
 $microsoft=$null -ne $signer -and $signer.GetNameInfo([Security.Cryptography.X509Certificates.X509NameType]::SimpleName,$false) -ceq 'Microsoft Corporation'
 OutputJson @{valid=($sig.Status -eq 'Valid' -and $microsoft); productVersion=$item.VersionInfo.ProductVersion; fileVersion=$item.VersionInfo.FileVersion}
 exit 0
}
if($Action -eq 'port') {
 $seen=@(Get-NetTCPConnection -ErrorAction Stop|Where-Object {$_.LocalPort -eq 4444})
 OutputJson @{free=($seen.Count -eq 0)};exit 0
}
function ProcessStamp($Row) { ([DateTime]$Row.CreationDate).ToUniversalTime().Ticks.ToString([Globalization.CultureInfo]::InvariantCulture) }
function ProcessRows { @(Get-CimInstance -ClassName Win32_Process -Property ProcessId,ParentProcessId,CreationDate,ExecutablePath) }
function ExactProcess([int]$Id,[string]$Stamp) {
 Require ($Id -gt 0 -and $Stamp -match '^[1-9][0-9]{0,19}$') 'win-team-process-identity'
 $p=@(Get-CimInstance -ClassName Win32_Process -Filter "ProcessId=$Id" -Property ProcessId,ParentProcessId,CreationDate,ExecutablePath)
 Require ($p.Count -eq 1 -and (ProcessStamp $p[0]) -ceq $Stamp -and $p[0].ExecutablePath) 'win-team-process-changed'
 return $p[0]
}
if($Action -eq 'stamp') {
 Require ($RootPid -gt 0) 'win-team-process-identity'
 $p=@(Get-CimInstance -ClassName Win32_Process -Filter "ProcessId=$RootPid" -Property ProcessId,ParentProcessId,CreationDate,ExecutablePath)
 Require ($p.Count -eq 1 -and $p[0].ExecutablePath) 'win-team-process-changed'
 OutputJson @{pid=[int]$p[0].ProcessId;parent=[int]$p[0].ParentProcessId;creation=(ProcessStamp $p[0]);image=[string]$p[0].ExecutablePath};exit 0
}
if($Action -eq 'facts') {
 Require ($RootPid -gt 0 -and $Creation -match '^[1-9][0-9]{0,19}$') 'win-team-process-identity'
 $all=ProcessRows
 $root=@($all|Where-Object {$_.ProcessId -eq $RootPid})
 Require ($root.Count -eq 1 -and (ProcessStamp $root[0]) -ceq $Creation) 'win-team-driver-changed'
 $ids=[Collections.Generic.HashSet[int]]::new(); [void]$ids.Add($RootPid)
 $rows=[Collections.Generic.List[object]]::new();$rows.Add($root[0])
 for($i=0;$i -lt $rows.Count;$i++) {
  Require ($rows.Count -le 64) 'win-team-process-bound'
  foreach($child in @($all|Where-Object {$_.ParentProcessId -eq $rows[$i].ProcessId -and $_.ProcessId -ne $RootPid})) {
   if($ids.Add([int]$child.ProcessId)){
    Require (([DateTime]$child.CreationDate) -ge ([DateTime]$rows[$i].CreationDate)) 'win-team-child-age'
    $rows.Add($child)
   }
  }
 }
 $tcp=@(Get-NetTCPConnection -ErrorAction Stop);$udp=@(Get-NetUDPEndpoint -ErrorAction Stop)
 $facts=@(foreach($p in $rows){
  Require ($p.ExecutablePath -and [IO.Path]::IsPathRooted($p.ExecutablePath)) 'win-team-child-image'
  $runtimeVersion=$null
  if([IO.Path]::GetFileName($p.ExecutablePath) -ieq 'msedgewebview2.exe'){
   $runtimeVersion=(Get-Item -LiteralPath $p.ExecutablePath).VersionInfo.ProductVersion
  }
  @{pid=[int]$p.ProcessId;parent=[int]$p.ParentProcessId;creation=(ProcessStamp $p);image=[string]$p.ExecutablePath;runtimeVersion=$runtimeVersion}
 })
 $listeners=@(foreach($socket in $tcp){
  if($socket.State -eq 'Listen' -and ($ids.Contains([int]$socket.OwningProcess) -or $socket.LocalPort -eq 4444)){
   @{pid=[int]$socket.OwningProcess;port=[int]$socket.LocalPort;loopback=[Net.IPAddress]::IsLoopback([Net.IPAddress]::Parse($socket.LocalAddress))}
  }
 })
 # Bounded snapshots, not isolation; never emit external addresses.
 $outside=@($tcp|Where-Object {$ids.Contains([int]$_.OwningProcess) -and $_.State -ne 'Listen' -and $_.RemotePort -ne 0 -and -not [Net.IPAddress]::IsLoopback([Net.IPAddress]::Parse($_.RemoteAddress))}).Count
 $udpCount=@($udp|Where-Object {$ids.Contains([int]$_.OwningProcess)}).Count
 OutputJson @{processes=$facts;listeners=$listeners;nonLoopbackTcp=$outside;udpEndpoints=$udpCount};exit 0
}
[void](ExactProcess $ProductPid $Creation)
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class PixhProbe {
 public delegate bool EnumProc(IntPtr h, IntPtr p);
 [DllImport("user32.dll")] private static extern bool EnumWindows(EnumProc proc, IntPtr p);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
 [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h,uint command);
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr h);
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h,StringBuilder s,int size);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h,StringBuilder s,int size);
 [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h,int id);
 [DllImport("user32.dll",SetLastError=true)] public static extern bool PostMessage(IntPtr h,uint msg,IntPtr w,IntPtr l);
 public static IntPtr[] Owned(uint owner) {
  var list=new List<IntPtr>();
  if(!EnumWindows((h,p)=>{ uint pid;GetWindowThreadProcessId(h,out pid);if(pid==owner && IsWindowVisible(h))list.Add(h);return true;},IntPtr.Zero))throw new Exception("win-team-enum-window");
  return list.ToArray();
 }
}
'@
function WinPid([IntPtr]$H) { [uint32]$id=0; [void][PixhProbe]::GetWindowThreadProcessId($H,[ref]$id);return [int]$id }
function WinTitle([IntPtr]$H) { $s=[Text.StringBuilder]::new(512);[void][PixhProbe]::GetWindowText($H,$s,$s.Capacity);$s.ToString() }
function WinClass([IntPtr]$H) { $s=[Text.StringBuilder]::new(128);[void][PixhProbe]::GetClassName($H,$s,$s.Capacity);$s.ToString() }
function ExactMain {
 $owned=@([PixhProbe]::Owned([uint32]$ProductPid)|Where-Object {(WinTitle $_) -ceq 'Pixh' -and [PixhProbe]::GetWindow($_,4) -eq [IntPtr]::Zero})
 Require ($owned.Count -eq 1) 'win-team-main-ambiguity'
 $h=$owned[0]
 if($Main -ne 0){Require ([UInt64]$h.ToInt64() -eq $Main) 'win-team-main-changed'}
 $uia=[System.Windows.Automation.AutomationElement]::FromHandle($h)
 Require ($null -ne $uia -and $uia.Current.ProcessId -eq $ProductPid -and [int64]$uia.Current.NativeWindowHandle -eq $h.ToInt64() -and $uia.Current.ControlType -eq [System.Windows.Automation.ControlType]::Window -and -not $uia.Current.IsOffscreen) 'win-team-main-uia'
 return $h
}
function ExactDialog([IntPtr]$Parent) {
 Require (-not [PixhProbe]::IsWindowEnabled($Parent)) 'win-team-modal-parent-enabled'
 $dialogs=@([PixhProbe]::Owned([uint32]$ProductPid)|Where-Object {(WinClass $_) -ceq '#32770' -and [PixhProbe]::GetWindow($_,4) -eq $Parent})
 Require ($dialogs.Count -eq 1) 'win-team-dialog-ambiguity'
 $h=$dialogs[0]
 Require ((WinTitle $h) -ceq 'Pixh - Enable native team catalog' -and [PixhProbe]::GetForegroundWindow() -eq $h -and [PixhProbe]::IsWindowEnabled($h)) 'win-team-dialog-owner-focus'
 $uia=[System.Windows.Automation.AutomationElement]::FromHandle($h)
 Require ($null -ne $uia -and $uia.Current.ProcessId -eq $ProductPid -and [int64]$uia.Current.NativeWindowHandle -eq $h.ToInt64() -and -not $uia.Current.IsOffscreen) 'win-team-dialog-uia'
 $children=$uia.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
 Require ($children.Count -le 64) 'win-team-dialog-control-bound'
 $body=@(foreach($child in $children){if($child.Current.ControlType -eq [System.Windows.Automation.ControlType]::Text -and $child.Current.ProcessId -eq $ProductPid -and -not $child.Current.IsOffscreen){$child.Current.Name.Replace([string][char]13+[char]10,[string][char]10)}})
 Require (@($body|Where-Object {$_ -ceq $ExpectedBody.Replace([string][char]13+[char]10,[string][char]10)}).Count -eq 1) 'win-team-dialog-body'
 $buttons=@{}
 foreach($id in @(6,7,2)) {
  $bh=[PixhProbe]::GetDlgItem($h,$id)
  Require ($bh -ne [IntPtr]::Zero -and (WinPid $bh) -eq $ProductPid -and [PixhProbe]::IsWindowVisible($bh) -and [PixhProbe]::IsWindowEnabled($bh)) 'win-team-dialog-button'
  $el=[System.Windows.Automation.AutomationElement]::FromHandle($bh)
  Require ($el.Current.ProcessId -eq $ProductPid -and [int64]$el.Current.NativeWindowHandle -eq $bh.ToInt64() -and $el.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button -and $el.Current.IsEnabled -and -not $el.Current.IsOffscreen) 'win-team-dialog-button-uia'
  $buttons[$id]=@($bh,$el)
 }
 return @{window=$h;buttons=$buttons}
}
$parent=ExactMain
if($Action -eq 'main') {
 Require ([PixhProbe]::IsWindowEnabled($parent)) 'win-team-main-disabled'
 if([PixhProbe]::GetForegroundWindow() -ne $parent){[void][PixhProbe]::SetForegroundWindow($parent);Start-Sleep -Milliseconds 100}
 Require ([PixhProbe]::GetForegroundWindow() -eq $parent) 'win-team-main-focus'
 OutputJson @{main=$parent.ToInt64().ToString();focused=$true};exit 0
}
if($Action -eq 'dialog') {
 Require ($Main -gt 0 -and $ExpectedBody.Length -gt 0 -and $ExpectedBody.Length -lt 2048) 'win-team-dialog-expected'
 $d=ExactDialog $parent
 OutputJson @{main=$parent.ToInt64().ToString();dialog=$d.window.ToInt64().ToString();bodyVerified=$true};exit 0
}
if($Action -eq 'deny') {
 Require ($Main -gt 0 -and $Dialog -gt 0 -and $ExpectedBody.Length -gt 0 -and $ExpectedBody.Length -lt 2048) 'win-team-dialog-expected'
 $first=ExactDialog $parent
 Require ([UInt64]$first.window.ToInt64() -eq $Dialog) 'win-team-dialog-changed'
 [void](ExactProcess $ProductPid $Creation)
 $parent2=ExactMain;$again=ExactDialog $parent2
 Require ($parent2 -eq $parent -and $again.window -eq $first.window -and $again.buttons[7][0] -eq $first.buttons[7][0]) 'win-team-dialog-changed'
 $pattern=$again.buttons[7][1].GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern)
 Require ($null -ne $pattern) 'win-team-dialog-no-invoke'
 $pattern.Invoke()
 OutputJson @{main=$parent.ToInt64().ToString();dialog=$again.window.ToInt64().ToString();buttonId=7;bodyVerified=$true};exit 0
}
if($Action -eq 'close') {
 Require ($Main -gt 0 -and [PixhProbe]::IsWindowEnabled($parent) -and [PixhProbe]::GetForegroundWindow() -eq $parent) 'win-team-close-owner'
 Require ([PixhProbe]::PostMessage($parent,0x0010,[IntPtr]::Zero,[IntPtr]::Zero)) 'win-team-close-request'
 OutputJson @{main=$parent.ToInt64().ToString();closeRequested=$true};exit 0
}
