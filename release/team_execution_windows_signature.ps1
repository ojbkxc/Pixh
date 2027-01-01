# Dedicated Windows OS Authenticode probe, no UIA/CIM/Add-Type or trust overrides.
param(
 [Parameter(Mandatory=$true)][ValidateSet('tool','runtime')][string]$Action,
 [Parameter(Mandatory=$true)][string]$DriverPath
)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
Set-StrictMode -Version Latest
function Require([bool]$Ok,[string]$Code) { if(-not $Ok){throw $Code} }
function OutputJson($Value) { ConvertTo-Json -Compress -Depth 7 -InputObject $Value }
trap {
 $code=$_.Exception.Message
 if($code -cne 'win-team-driver-path'){$code='win-team-native-probe'}
 OutputJson @{refused=$code}
 exit 1
}
if($Action -in @('tool','runtime')) {
 $name=if($Action -eq 'tool'){'msedgedriver.exe'}else{'msedgewebview2.exe'}
 Require ([IO.Path]::IsPathRooted($DriverPath) -and [IO.Path]::GetFileName($DriverPath) -ieq $name) 'win-team-driver-path'
 [Console]::Error.WriteLine('PIXH_WIN_SIGNATURE_BEGIN')
 $sig=Get-AuthenticodeSignature -LiteralPath $DriverPath
 [Console]::Error.WriteLine('PIXH_WIN_SIGNATURE_END')
 $item=Get-Item -LiteralPath $DriverPath
 $signer=$sig.SignerCertificate
 $microsoft=$null -ne $signer -and $signer.GetNameInfo([Security.Cryptography.X509Certificates.X509NameType]::SimpleName,$false) -ceq 'Microsoft Corporation'
 [Console]::Error.WriteLine('PIXH_WIN_SIGNATURE_VERSION_END')
 OutputJson @{valid=($sig.Status -eq 'Valid' -and $microsoft); productVersion=$item.VersionInfo.ProductVersion; fileVersion=$item.VersionInfo.FileVersion}
 exit 0
}
