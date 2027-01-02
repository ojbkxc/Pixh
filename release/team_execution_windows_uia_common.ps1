# Shared read-only Windows ownership and UIA identities; definitions only apart from assembly load.
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class PixhReadOnly {
 public delegate bool EnumProc(IntPtr h,IntPtr p);
 [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc p,IntPtr x);
 [StructLayout(LayoutKind.Sequential)] struct FileTime { public uint low,high; }
 [DllImport("kernel32.dll",SetLastError=true)] static extern IntPtr OpenProcess(uint access,bool inherit,uint pid);
 [DllImport("kernel32.dll")] static extern uint GetProcessId(IntPtr h);
 [DllImport("kernel32.dll")] static extern uint WaitForSingleObject(IntPtr h,uint timeout);
 [DllImport("kernel32.dll",SetLastError=true)] static extern bool GetProcessTimes(IntPtr h,out FileTime created,out FileTime exited,out FileTime kernel,out FileTime user);
 [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
 public static ulong ProcessCreation(uint pid) {
  IntPtr h=OpenProcess(0x1000|0x100000,false,pid);
  if(h==IntPtr.Zero)throw new Exception("process");
  try {
   FileTime c,e,k,u;
   if(GetProcessId(h)!=pid || WaitForSingleObject(h,0)!=258 || !GetProcessTimes(h,out c,out e,out k,out u) || WaitForSingleObject(h,0)!=258)throw new Exception("process");
   return ((ulong)c.high<<32)|c.low;
  } finally { CloseHandle(h); }
 }
 // WMI CIM_DATETIME stores six fractional decimal digits (microseconds).
 // Exact native FILETIME is checked separately, not weakened to this grain.
 public static bool SameCimMicrosecond(ulong exact,long cim) {
  return cim>=0 && exact/10==(ulong)cim/10;
 }

 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr h);
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h,int id);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h,StringBuilder s,int n);
 [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h,uint c);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h,StringBuilder s,int n);
 public static IntPtr[] Owned(uint pid) {
  var a=new List<IntPtr>(); if(!EnumWindows((h,p)=>{uint id;GetWindowThreadProcessId(h,out id);if(id==pid&&IsWindowVisible(h))a.Add(h);return true;},IntPtr.Zero))throw new Exception("window");return a.ToArray();
 }
}
'@
function Stamp($row){([DateTime]$row.CreationDate).ToUniversalTime().Ticks.ToString([Globalization.CultureInfo]::InvariantCulture)}
function Rows { @(Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId,CreationDate,ExecutablePath) }
function Product($rows){
 $r=@($rows|Where-Object {$_.ProcessId -eq $ProductPid})
 Require ($Creation -cmatch '^[1-9][0-9]{0,19}$') 'process'
 $expected=[uint64]::Parse($Creation,[Globalization.CultureInfo]::InvariantCulture)
 Require ($r.Count -eq 1 -and $r[0].ExecutablePath -ieq $NativePath -and
          [PixhReadOnly]::ProcessCreation([uint32]$ProductPid) -eq $expected -and
          [PixhReadOnly]::SameCimMicrosecond($expected,([DateTime]$r[0].CreationDate).ToUniversalTime().ToFileTimeUtc())) 'process'
 return $r[0]
}
function Title([IntPtr]$h){$s=[Text.StringBuilder]::new(512);[void][PixhReadOnly]::GetWindowText($h,$s,$s.Capacity);$s.ToString()}
function MainWindow{
 $found=@([PixhReadOnly]::Owned([uint32]$ProductPid)|Where-Object {(Title $_) -ceq 'Pixh' -and [PixhReadOnly]::GetWindow($_,4) -eq [IntPtr]::Zero -and [PixhReadOnly]::IsWindowEnabled($_)})
 Require ($found.Count -eq 1) 'window';return $found[0]
}
function OwnedIdentity([int]$targetId,$rows){
 $seen=[Collections.Generic.HashSet[int]]::new()
 $current=$targetId;$first=$null;$previous=$null
 for($depth=0;$depth -lt 32;$depth++){
  Require ($seen.Add($current)) 'control-owner'
  $r=@($rows|Where-Object {$_.ProcessId -eq $current});Require ($r.Count -eq 1 -and $r[0].ExecutablePath) 'control-owner'
  if($null -eq $first){$first=$r[0]}
  if($null -ne $previous){Require (([DateTime]$previous.CreationDate) -ge ([DateTime]$r[0].CreationDate)) 'control-owner'}
  if($current -eq $ProductPid){
   [void](Product $rows)
   if($targetId -ne $ProductPid){
    $bases=@("${env:ProgramFiles(x86)}","$env:ProgramFiles","$env:LOCALAPPDATA")
    $paths=@(foreach($base in $bases){if($base){Join-Path $base ("Microsoft\EdgeWebView\Application\"+$RuntimeVersion+"\msedgewebview2.exe")}})
    Require ($first.ExecutablePath -iin $paths -and (Get-Item -LiteralPath $first.ExecutablePath).VersionInfo.ProductVersion -ceq $RuntimeVersion) 'control-owner'
   }
   return (Stamp $first)+'|'+$first.ExecutablePath
  }
  $previous=$r[0];$current=[int]$r[0].ParentProcessId;Require ($current -gt 0) 'control-owner'
 }
 throw 'control-owner'
}
function UnderRoot($el,$root){
 $walker=[System.Windows.Automation.TreeWalker]::RawViewWalker
 for($depth=0;$depth -lt 64;$depth++){
  if([System.Windows.Automation.Automation]::Compare($el,$root)){return $true}
  $el=$walker.GetParent($el);if($null -eq $el){break}
 }
 return $false
}
