$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($env:RUNNER_OS -ne 'Windows' -or $env:RUNNER_ARCH -ne 'X64') { throw 'consent-loader-wrong-host' }
# No arbitrary filename from renderer, user or a stale glob. Select exactly the
# compiler artifact for this named test on the same locked dependency graph.
$lines = @(& cargo test --locked -p pixh-desktop --features native-os-consent --test native_consent_policy --no-run --message-format=json)
if ($LASTEXITCODE -ne 0) { throw 'consent-loader-no-run-failed' }
if ($lines.Count -gt 20000) { throw 'consent-loader-cargo-messages-bound' }
$selected = @()
foreach ($line in $lines) {
    if ($line.Length -gt 2097152) { throw 'consent-loader-cargo-line-bound' }
    $record = $line | ConvertFrom-Json -AsHashtable
    if ($record -is [System.Collections.IDictionary] -and $record.Contains('reason') -and $record['reason'] -eq 'compiler-artifact' -and $record.Contains('target') -and $record['target'] -is [System.Collections.IDictionary] -and $record['target'].Contains('name') -and $record['target']['name'] -eq 'native_consent_policy' -and $record.Contains('profile') -and $record['profile'] -is [System.Collections.IDictionary] -and $record['profile'].Contains('test') -and $record['profile']['test'] -eq $true -and $record.Contains('executable') -and $record['executable']) {
        $selected += [string]$record['executable']
    }
}
if ($selected.Count -ne 1) { throw 'consent-loader-artifact-count' }
$exe = [IO.Path]::GetFullPath($selected[0])
$expected = [IO.Path]::GetFullPath((Join-Path $PWD 'target/debug/deps'))
if (-not [String]::Equals([IO.Path]::GetDirectoryName($exe), $expected, [StringComparison]::OrdinalIgnoreCase) -or [IO.Path]::GetFileName($exe) -cnotmatch '^native_consent_policy-[0-9a-f]{16}\.exe$') { throw 'consent-loader-artifact-scope' }
$file = Get-Item -LiteralPath $exe
if ($file.PSIsContainer -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $file.Length -le 0 -or $file.Length -gt 536870912) { throw 'consent-loader-artifact-type' }
# Fixed official installer and installed host-x64 tool, never repo PATH DLLs.
$programFilesX86 = [Environment]::GetFolderPath([Environment+SpecialFolder]::ProgramFilesX86)
$vswhere = Join-Path $programFilesX86 'Microsoft Visual Studio/Installer/vswhere.exe'
if (-not (Test-Path -LiteralPath $vswhere -PathType Leaf)) { throw 'consent-loader-vswhere-absent' }
$toolPaths = @(& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe')
if ($LASTEXITCODE -ne 0 -or $toolPaths.Count -eq 0 -or $toolPaths.Count -gt 16) { throw 'consent-loader-dumpbin-absent' }
$dumpbin = [IO.Path]::GetFullPath(($toolPaths | Sort-Object -Descending | Select-Object -First 1))
$allowedToolRoots = @([Environment]::GetFolderPath([Environment+SpecialFolder]::ProgramFiles), $programFilesX86) | ForEach-Object { [IO.Path]::GetFullPath((Join-Path $_ 'Microsoft Visual Studio')) + [IO.Path]::DirectorySeparatorChar }
if (@($allowedToolRoots | Where-Object { $dumpbin.StartsWith($_,[StringComparison]::OrdinalIgnoreCase) }).Count -eq 0 -or $dumpbin -notmatch '\\VC\\Tools\\MSVC\\[0-9.]+\\bin\\Hostx64\\x64\\dumpbin\.exe$') { throw 'consent-loader-dumpbin-scope' }
$dumpFile = Get-Item -LiteralPath $dumpbin
if ($dumpFile.PSIsContainer -or ($dumpFile.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'consent-loader-dumpbin-type' }
$imports = @(& $dumpbin /NOLOGO /IMPORTS $exe)
if ($LASTEXITCODE -ne 0 -or $imports.Count -gt 20000) { throw 'consent-loader-import-inspection' }
$dlls = @($imports | ForEach-Object {
    if ($_ -match '^\s*([A-Za-z0-9_.-]{1,128}\.dll)\s*$') { $Matches[1].ToLowerInvariant() }
} | Sort-Object -Unique)
if ($dlls.Count -eq 0 -or $dlls.Count -gt 128) { throw 'consent-loader-import-format' }
# Known primary candidate; exact symbol boundary, not arbitrary raw output.
$taskDialog = @($imports | Where-Object { $_ -match '\bTaskDialogIndirect\b' }).Count -gt 0
$messageBox = @($imports | Where-Object { $_ -match '\bMessageBoxW\b' }).Count -gt 0
$systemControls = Join-Path ([Environment]::SystemDirectory) 'comctl32.dll'
$controlsFile = Get-Item -LiteralPath $systemControls
if ($controlsFile.PSIsContainer -or ($controlsFile.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $controlsFile.Length -gt 67108864) { throw 'consent-loader-system-controls-type' }
$exports = @(& $dumpbin /NOLOGO /EXPORTS $systemControls)
if ($LASTEXITCODE -ne 0 -or $exports.Count -gt 20000) { throw 'consent-loader-exports-inspection' }
$baselineExportsTask = @($exports | Where-Object { $_ -match '\bTaskDialogIndirect\b' }).Count -gt 0
# System32 export observation alone does NOT model WinSxS selection.
$kitRoot = Join-Path $programFilesX86 'Windows Kits/10/bin'
$mtCandidates = @(Get-ChildItem -LiteralPath $kitRoot -Directory | Where-Object { $_.Name -match '^10\.0\.[0-9]+\.0$' } | Sort-Object {[version]$_.Name} -Descending | ForEach-Object { Join-Path $_.FullName 'x64/mt.exe' } | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf })
if ($mtCandidates.Count -eq 0 -or $mtCandidates.Count -gt 32) { throw 'consent-loader-mt-absent' }
$mt = Get-Item -LiteralPath $mtCandidates[0]
if ($mt.PSIsContainer -or ($mt.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'consent-loader-mt-type' }
$xmlPath = Join-Path $env:RUNNER_TEMP ('pixh-consent-manifest-' + [Guid]::NewGuid().ToString('N') + '.xml')
if (Test-Path -LiteralPath $xmlPath) { throw 'consent-loader-scratch-collision' }
$manifest = 'unavailable'
$mtExit = -1
try {
    $null = & $mt.FullName -nologo "-inputresource:$exe;#1" "-out:$xmlPath" 2>&1
    $mtExit = $LASTEXITCODE
    if ($mtExit -eq 0 -and (Test-Path -LiteralPath $xmlPath -PathType Leaf)) {
        $xmlFile = Get-Item -LiteralPath $xmlPath
        if ($xmlFile.Length -le 0 -or $xmlFile.Length -gt 65536 -or ($xmlFile.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'consent-loader-manifest-size' }
        # Explicit no DTD or external resolver; local extracted literal XML only.
        $settings = [Xml.XmlReaderSettings]::new()
        $settings.DtdProcessing = [Xml.DtdProcessing]::Prohibit
        $settings.XmlResolver = $null
        $settings.MaxCharactersInDocument = 65536
        $reader = [Xml.XmlReader]::Create($xmlPath,$settings)
        try {
            $document = [Xml.XmlDocument]::new()
            $document.XmlResolver = $null
            $document.Load($reader)
        } finally { $reader.Dispose() }
        $identities = @($document.SelectNodes("//*[local-name()='dependentAssembly']/*[local-name()='assemblyIdentity' and @name='Microsoft.Windows.Common-Controls']"))
        $manifest = if ($identities.Count -eq 1 -and $identities[0].GetAttribute('version') -eq '6.0.0.0' -and $identities[0].GetAttribute('publicKeyToken') -eq '6595b64144ccf1df') { 'common-controls-v6' } elseif ($identities.Count -eq 0) { 'present-no-common-controls' } else { 'different-common-controls-identity' }
    } else {
        # mt failed; absence is not proven. Never report absence from this alone.
        $manifest = 'resource-extraction-unavailable'
    }
} finally {
    if (Test-Path -LiteralPath $xmlPath -PathType Leaf) {
        $created = Get-Item -LiteralPath $xmlPath
        if ($created.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'consent-loader-scratch-reparse' }
        Remove-Item -LiteralPath $xmlPath
    }
}
[ordered]@{
    evidence='static-windows-consent-loader-observation-v1'
    executableSha256=(Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
    importDlls=$dlls
    importsTaskDialogIndirect=$taskDialog
    importsMessageBoxW=$messageBox
    baselineSystem32ExportsTaskDialogIndirect=$baselineExportsTask
    embeddedManifestResource1=$manifest
    manifestToolExit=$mtExit
} | ConvertTo-Json -Compress
# This gate checks the exact activation context on the current linked test
# executable. Keep executing the independent real policy test even on failure.
if ($mtExit -ne 0 -or $manifest -ne 'common-controls-v6') {
    throw 'consent-loader-common-controls-v6-required'
}
