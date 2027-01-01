# Real Windows UIA/Win32, only the owned product process. No WebView injection.
param([int]$ExpectedPid,[string]$ExpectedNativePath)
$ErrorActionPreference='Stop'
if ($env:GITHUB_ACTIONS -cne 'true' -or $env:CI -cne 'true' -or
    $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:RUNNER_OS -cne 'Windows' -or
    $env:RUNNER_ARCH -cne 'X64' -or $env:GITHUB_REPOSITORY_ID -cne '1519224815' -or
    $env:PIXH_PRODUCT_UI_AUDIT_INTENT -cne 'verify-product-ui-setup-denied-send') {
    throw 'product-ui-hosted-intent'
}
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,WindowsBase,System.Windows.Forms
Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class PixhUiNative {
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr hwnd,uint command);
  [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr hwnd,int id);
  [DllImport("user32.dll")] public static extern IntPtr GetParent(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint pid);
  [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr hwnd,StringBuilder b,int n);
  [DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr hwnd,StringBuilder b,int n);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags,uint x,uint y,uint data,UIntPtr extra);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd,uint msg,IntPtr w,IntPtr l);
}
'@

function Owned-Process {
    $p=Get-Process -Id $ExpectedPid -ErrorAction Stop
    if ($p.Path -ine $ExpectedNativePath -or $p.SessionId -ne (Get-Process -Id $PID).SessionId) {
        throw 'product-ui-process-identity'
    }
    $p
}
function Window-String([IntPtr]$Hwnd,[bool]$Class) {
    $b=New-Object System.Text.StringBuilder 4096
    if ($Class) { [void][PixhUiNative]::GetClassName($Hwnd,$b,$b.Capacity) }
    else { [void][PixhUiNative]::GetWindowText($Hwnd,$b,$b.Capacity) }
    $b.ToString()
}
function Owned-Hwnd([IntPtr]$Hwnd) {
    if ($Hwnd -eq [IntPtr]::Zero) { return $false }
    [uint32]$owner=0
    [void][PixhUiNative]::GetWindowThreadProcessId($Hwnd,[ref]$owner)
    return ($owner -eq [uint32]$ExpectedPid)
}
function Main-Window {
    $deadline=[DateTime]::UtcNow.AddSeconds(25)
    do {
        $p=Owned-Process
        $p.Refresh()
        $h=$p.MainWindowHandle
        if ((Owned-Hwnd $h) -and [PixhUiNative]::IsWindowVisible($h) -and
            (Window-String $h $false) -ceq 'Pixh') { return $h }
        Start-Sleep -Milliseconds 150
    } while ([DateTime]::UtcNow -lt $deadline)
    throw 'product-ui-main-window'
}
function Main-Focus {
    [void](Owned-Process)
    if (-not (Owned-Hwnd $main) -or -not [PixhUiNative]::IsWindowEnabled($main)) { throw 'product-ui-main-modal' }
    [void][PixhUiNative]::SetForegroundWindow($main)
    if ([PixhUiNative]::GetForegroundWindow() -ne $main) { throw 'product-ui-no-focus' }
}
function Exact-Control([string]$Name,[System.Windows.Automation.ControlType]$Type,[bool]$RequireEnabled=$true) {
    $deadline=[DateTime]::UtcNow.AddSeconds(20)
    do {
        [void](Owned-Process)
        $root=[System.Windows.Automation.AutomationElement]::FromHandle($main)
        $n=[System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::NameProperty,$Name)
        $t=[System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::ControlTypeProperty,$Type)
        $c=[System.Windows.Automation.AndCondition]::new([System.Windows.Automation.Condition[]]@($n,$t))
        $found=@($root.FindAll([System.Windows.Automation.TreeScope]::Descendants,$c) |
                 Where-Object { -not $_.Current.IsOffscreen -and (-not $RequireEnabled -or $_.Current.IsEnabled) })
        if ($found.Count -eq 1) { return $found[0] }
        if ($found.Count -gt 1) { throw 'product-ui-ambiguous-control' }
        Start-Sleep -Milliseconds 150
    } while ([DateTime]::UtcNow -lt $deadline)
    throw 'product-ui-control-unavailable'
}
function Visible-Status([string]$Name) {
    $deadline=[DateTime]::UtcNow.AddSeconds(20)
    do {
        [void](Owned-Process)
        $root=[System.Windows.Automation.AutomationElement]::FromHandle($main)
        $c=[System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::NameProperty,$Name)
        $found=@($root.FindAll([System.Windows.Automation.TreeScope]::Descendants,$c) |
                 Where-Object { -not $_.Current.IsOffscreen -and
                    $_.Current.ControlType -in @([System.Windows.Automation.ControlType]::Text,
                      [System.Windows.Automation.ControlType]::Group,[System.Windows.Automation.ControlType]::StatusBar) })
        # A live-region parent and its text node can expose the exact same
        # accessible name. Accept only a single ancestry chain, not two
        # unrelated matching elements.
        if ($found.Count -gt 0) {
            for ($i=1;$i -lt $found.Count;$i++) {
                if (-not (Same-Or-Descendant $found[$i] $found[0]) -and
                    -not (Same-Or-Descendant $found[0] $found[$i])) { throw 'product-ui-status-ambiguous' }
            }
            return
        }
        Start-Sleep -Milliseconds 150
    } while ([DateTime]::UtcNow -lt $deadline)
    throw 'product-ui-status-unavailable'
}
function Same-Or-Descendant($Actual,$Expected) {
    $walker=[System.Windows.Automation.TreeWalker]::RawViewWalker
    for ($i=0;$i -lt 32 -and $null -ne $Actual;$i++) {
        if ([System.Windows.Automation.Automation]::Compare($Actual,$Expected)) { return $true }
        $Actual=$walker.GetParent($Actual)
    }
    return $false
}
function Click-Control([string]$Name,[System.Windows.Automation.ControlType]$Type) {
    Main-Focus
    $e=Exact-Control $Name $Type
    $p=$e.GetClickablePoint()
    # Prove the point still addresses this exact UIA target, not a foreign
    # window. Native mouse input is asynchronous, so a modal cannot deadlock
    # the controller via a blocking UIA Invoke call.
    $actual=[System.Windows.Automation.AutomationElement]::FromPoint($p)
    if (-not (Same-Or-Descendant $actual $e) -or [PixhUiNative]::GetForegroundWindow() -ne $main) {
        throw 'product-ui-click-point'
    }
    if (-not [PixhUiNative]::SetCursorPos([int]$p.X,[int]$p.Y)) { throw 'product-ui-cursor' }
    if ([PixhUiNative]::GetForegroundWindow() -ne $main -or
        -not (Same-Or-Descendant ([System.Windows.Automation.AutomationElement]::FromPoint($p)) $e)) {
        throw 'product-ui-click-point-changed'
    }
    [PixhUiNative]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
    [PixhUiNative]::mouse_event(4,0,0,0,[UIntPtr]::Zero)
}
function Set-Edit([string]$Name,[string]$Value) {
    Main-Focus
    $e=Exact-Control $Name ([System.Windows.Automation.ControlType]::Edit)
    $e.SetFocus()
    if (-not (Same-Or-Descendant ([System.Windows.Automation.AutomationElement]::FocusedElement) $e) -or
        [PixhUiNative]::GetForegroundWindow() -ne $main) { throw 'product-ui-edit-focus' }
    # Values are fixed non-secret ASCII fixture strings; use genuine focused
    # keyboard input, never raw JS assignment or hidden bridge.
    [System.Windows.Forms.SendKeys]::SendWait('^a')
    [System.Windows.Forms.SendKeys]::SendWait($Value)
    $v=$e.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern)
    if ($v.Current.Value -cne $Value) { throw 'product-ui-edit-readback' }
}
function Select-Anonymous {
    Main-Focus
    $e=Exact-Control '认证方式' ([System.Windows.Automation.ControlType]::ComboBox)
    $expand=$e.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
    $expand.Expand()
    $option=Exact-Control '无需密钥' ([System.Windows.Automation.ControlType]::ListItem)
    if (-not (Same-Or-Descendant $option $e)) { throw 'product-ui-option-scope' }
    $selection=$option.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
    $selection.Select()
    if (-not $selection.Current.IsSelected) { throw 'product-ui-option-readback' }
    $expand.Collapse()
}
function Native-Decision([string]$Title,[int]$Button,[string[]]$MustContain) {
    # Setup/migration affirmative Win32 IDYES=6; sending **only** IDNO=7.
    if (($Title -ceq 'Pixh - Confirm provider request' -and $Button -ne 7) -or
        ($Title -cin @('Pixh - Enable model runtime','Pixh - Confirm provider configuration') -and $Button -ne 6) -or
        $Title -cnotin @('Pixh - Enable model runtime','Pixh - Confirm provider configuration','Pixh - Confirm provider request')) {
        throw 'product-ui-decision-policy'
    }
    $deadline=[DateTime]::UtcNow.AddSeconds(20)
    do {
        [void](Owned-Process)
        $dialog=[PixhUiNative]::GetWindow($main,6) # GW_ENABLEDPOPUP
        # Same short-circuit ownership/visibility/title predicates. Only the
        # fixed outcome of the last probe is retained, never HWNDs or text.
        $candidateMatches=$false
        if ($dialog -eq $main -or -not (Owned-Hwnd $dialog)) { $script:dialogProbe='NO_OWNED_POPUP' }
        elseif (-not [PixhUiNative]::IsWindowVisible($dialog)) { $script:dialogProbe='OWNED_NOT_VISIBLE' }
        elseif ([PixhUiNative]::IsWindowEnabled($main)) { $script:dialogProbe='MAIN_ENABLED' }
        elseif ([PixhUiNative]::GetWindow($dialog,4) -ne $main) { $script:dialogProbe='OWNER_MISMATCH' }
        elseif ((Window-String $dialog $true) -cne '#32770' -or (Window-String $dialog $false) -cne $Title) { $script:dialogProbe='CLASS_OR_TITLE_MISMATCH' }
        else { $script:dialogProbe='MATCHED'; $candidateMatches=$true }
        if ($candidateMatches) {
            $dialogRoot=[System.Windows.Automation.AutomationElement]::FromHandle($dialog)
            $texts=@($dialogRoot.FindAll([System.Windows.Automation.TreeScope]::Descendants,
                    [System.Windows.Automation.Condition]::TrueCondition) |
                    ForEach-Object { $_.Current.Name }) -join ' '
            foreach ($required in $MustContain) {
                if (-not $texts.Contains($required)) { throw 'product-ui-dialog-content' }
            }
            $buttonHwnd=[PixhUiNative]::GetDlgItem($dialog,$Button)
            if (-not (Owned-Hwnd $buttonHwnd) -or [PixhUiNative]::GetParent($buttonHwnd) -ne $dialog -or
                (Window-String $buttonHwnd $true) -cne 'Button' -or
                -not [PixhUiNative]::IsWindowVisible($buttonHwnd) -or -not [PixhUiNative]::IsWindowEnabled($buttonHwnd)) {
                throw 'product-ui-native-button'
            }
            # Actual native MessageBox button interaction, not host callback.
            if (-not [PixhUiNative]::PostMessage($buttonHwnd,0x00F5,[IntPtr]::Zero,[IntPtr]::Zero)) {
                throw 'product-ui-native-button-refused'
            }
            while ([DateTime]::UtcNow -lt $deadline) {
                if (-not [PixhUiNative]::IsWindowVisible($dialog) -and [PixhUiNative]::IsWindowEnabled($main)) { return }
                Start-Sleep -Milliseconds 100
            }
            throw 'product-ui-dialog-not-dismissed'
        }
        Start-Sleep -Milliseconds 100
    } while ([DateTime]::UtcNow -lt $deadline)
    throw 'product-ui-native-dialog-unavailable'
}
$script:refusalPhase='MAIN_WINDOW'
$script:dialogProbe='NONE'
try {
    $main=Main-Window
    Write-Output 'PIXH_PRODUCT_UI_STAGE_MAIN'
    $ButtonType=[System.Windows.Automation.ControlType]::Button
    $script:refusalPhase='OPEN_SETTINGS'
    Click-Control '设置' $ButtonType
    Write-Output 'PIXH_PRODUCT_UI_STAGE_SETTINGS'
    $script:refusalPhase='MIGRATION_CONTROL'
    Click-Control '启用原生模型服务' $ButtonType
    $script:refusalPhase='MIGRATION_DIALOG'
    $script:dialogProbe='NONE'
    Native-Decision 'Pixh - Enable model runtime' 6 @('Catalog revision: 2','verify a private backup','This does not send a model request')
    $script:refusalPhase='MIGRATION_STATUS'
    Visible-Status '原生模型服务已启用。'
    Write-Output 'PIXH_PRODUCT_UI_STAGE_MIGRATION'
    $script:refusalPhase='PROFILE_ENDPOINT'
    Set-Edit '完整 HTTPS Chat Completions 地址（不含 API Key，不自动追加路径）' 'https://example.test/v1/chat/completions'
    $script:refusalPhase='PROFILE_MODEL'
    Set-Edit '模型 ID' 'fixture-model'
    $script:refusalPhase='PROFILE_AUTH'
    Select-Anonymous
    $script:refusalPhase='PROFILE_CREATE'
    Click-Control '确认并创建模型配置' $ButtonType
    $script:refusalPhase='PROFILE_DIALOG'
    $script:dialogProbe='NONE'
    Native-Decision 'Pixh - Confirm provider configuration' 6 @('https://example.test:443/v1/chat/completions','Model: fixture-model','Anonymous; no credential.','No model request will be sent by setup.')
    $script:refusalPhase='PROFILE_STATUS'
    Visible-Status '模型配置已启用，发送前仍需原生确认。'
    Write-Output 'PIXH_PRODUCT_UI_STAGE_PROFILE'
    $script:refusalPhase='OPEN_CHAT'
    Click-Control '对话' $ButtonType
    $script:refusalPhase='CHAT_REFRESH'
    Click-Control '读取原生记录' $ButtonType
    $script:refusalPhase='CHAT_STATUS'
    Visible-Status '此工作区尚无原生记录。'
    Write-Output 'PIXH_PRODUCT_UI_STAGE_CHAT'
    $script:refusalPhase='CHAT_INPUT'
    Set-Edit '工作区消息' 'Pixh denial fixture'
    $script:refusalPhase='SEND_CONTROL'
    Click-Control '发送给模型' $ButtonType
    $script:refusalPhase='SEND_DIALOG'
    $script:dialogProbe='NONE'
    Native-Decision 'Pixh - Confirm provider request' 7 @('https://example.test:443/v1/chat/completions','Model: fixture-model','Context: 1 messages, 19 content bytes','User message: 3 / catalog revision 3','No automatic resend.')
    # Browser's accessible status is actual host-derived UI, not an injected fixture.
    $script:refusalPhase='SEND_STATUS'
    Visible-Status '消息已保存；未批准发送。'
    $script:refusalPhase='SEND_TEXT'
    Visible-Status 'Pixh denial fixture'
    Write-Output 'PIXH_PRODUCT_UI_STAGE_DENIED'
    $script:refusalPhase='CLOSE'
    Main-Focus
    $p=Owned-Process
    $p.Refresh()
    if ($p.MainWindowHandle -ne $main -or -not $p.CloseMainWindow()) { throw 'product-ui-normal-close-refused' }
    Write-Output 'PIXH_PRODUCT_UI_STAGE_CLOSED'
    Write-Output 'PIXH_PRODUCT_UI_SETTINGS_DENIAL_OBSERVED_V1'
} catch {
    # Only exact fixed exception categories are emitted. Unknown native or
    # UIA exceptions are deliberately unclassified; no message/stack dump.
    $allowedPhases=@('MAIN_WINDOW','OPEN_SETTINGS','MIGRATION_CONTROL','MIGRATION_DIALOG','MIGRATION_STATUS','PROFILE_ENDPOINT','PROFILE_MODEL','PROFILE_AUTH','PROFILE_CREATE','PROFILE_DIALOG','PROFILE_STATUS','OPEN_CHAT','CHAT_REFRESH','CHAT_STATUS','CHAT_INPUT','SEND_CONTROL','SEND_DIALOG','SEND_STATUS','SEND_TEXT','CLOSE')
    $allowedReasons=@('product-ui-process-identity','product-ui-main-window','product-ui-main-modal','product-ui-no-focus','product-ui-ambiguous-control','product-ui-control-unavailable','product-ui-status-ambiguous','product-ui-status-unavailable','product-ui-click-point','product-ui-cursor','product-ui-click-point-changed','product-ui-edit-focus','product-ui-edit-readback','product-ui-option-scope','product-ui-option-readback','product-ui-decision-policy','product-ui-dialog-content','product-ui-native-button','product-ui-native-button-refused','product-ui-dialog-not-dismissed','product-ui-native-dialog-unavailable','product-ui-normal-close-refused')
    $allowedProbes=@('NO_OWNED_POPUP','OWNED_NOT_VISIBLE','MAIN_ENABLED','OWNER_MISMATCH','CLASS_OR_TITLE_MISMATCH','MATCHED')
    $phase='UNKNOWN'; if ($script:refusalPhase -cin $allowedPhases) { $phase=$script:refusalPhase }
    $reason='UNCLASSIFIED'; if ($_.Exception.Message -cin $allowedReasons) { $reason=$_.Exception.Message.Substring(11).Replace('-','_').ToUpperInvariant() }
    $probe='NONE'; if ($reason -ceq 'NATIVE_DIALOG_UNAVAILABLE' -and $script:dialogProbe -cin $allowedProbes) { $probe=$script:dialogProbe }
    Write-Output ('PIXH_PRODUCT_UI_REFUSAL_V1='+$phase+':'+$reason+':'+$probe)
    exit 1
}
