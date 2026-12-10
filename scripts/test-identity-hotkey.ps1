# Run on an interactive Windows desktop with an empty or plain-text clipboard.
param(
    [string]$IdentitydPath = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target\release\identityd.exe'),
    [switch]$CheckApplications
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not (Test-Path -LiteralPath $IdentitydPath -PathType Leaf)) {
    throw 'Build the default daemon with cargo build --locked --release -p identityd --target-dir target.'
}
$exe = (Resolve-Path -LiteralPath $IdentitydPath).ProviderPath
Add-Type -AssemblyName System.Windows.Forms
if (-not ('IdentityHotkeyWindows' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class IdentityHotkeyWindows {
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, IntPtr pid);
    [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] private static extern bool AttachThreadInput(uint source, uint target, bool attach);
    [DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber();
    [DllImport("user32.dll")] private static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
    public static void ActivateWindow(IntPtr window) {
        if (SetForegroundWindow(window)) return;
        uint foreground = GetWindowThreadProcessId(GetForegroundWindow(), IntPtr.Zero);
        uint current = GetCurrentThreadId();
        if (foreground == 0 || foreground == current || !AttachThreadInput(current, foreground, true)) return;
        try { SetForegroundWindow(window); }
        finally { AttachThreadInput(current, foreground, false); }
    }
    public static void PressHotkey() {
        keybd_event(0x11, 0, 0, UIntPtr.Zero); // Ctrl, Shift, I
        keybd_event(0x10, 0, 0, UIntPtr.Zero);
        keybd_event(0x49, 0, 0, UIntPtr.Zero);
        keybd_event(0x49, 0, 2, UIntPtr.Zero);
        keybd_event(0x10, 0, 2, UIntPtr.Zero);
        keybd_event(0x11, 0, 2, UIntPtr.Zero);
    }
}
'@
}

function Invoke-Identity([string[]]$Arguments) {
    & $exe --root $workDir @Arguments | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "identityd $($Arguments[0]) exited with code $LASTEXITCODE." }
}

function Read-HotkeyBlock([IntPtr]$Window, [string]$Title, [string]$Application, [ref]$Checkpoint, [string]$DeniedValue) {
    # Service the fixture's native WM_GETTEXT requests, and allow the listener's 300ms debounce.
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        [Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 10
    } while ($timer.ElapsedMilliseconds -lt 350)
    $copyLog = 'hotkey triggered: compiled context copied to clipboard'
    $copiesBefore = @(Select-String -LiteralPath $log -SimpleMatch $copyLog).Count
    if ($DeniedValue) {
        $denialLog = 'hotkey trigger failed to build context: blocked capture content: credential marker `api_key=`'
        $denialsBefore = @(Select-String -LiteralPath $errors -SimpleMatch $denialLog).Count
    }
    [IdentityHotkeyWindows]::ActivateWindow($Window)
    if ($Window -eq $form.Handle -and -not $editor.Focus()) { throw 'Could not focus the fixture text box.' }
    if ([IdentityHotkeyWindows]::GetForegroundWindow() -ne $Window -or ($Window -eq $form.Handle -and -not $editor.Focused)) {
        throw "The $Application fixture lost focus before copying $Title. No hotkey was sent."
    }
    $before = [IdentityHotkeyWindows]::GetClipboardSequenceNumber()
    if ($before -ne $Checkpoint.Value) { throw 'Clipboard changed between hotkey checks.' }
    [IdentityHotkeyWindows]::PressHotkey()
    $timer.Restart()
    do {
        [Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 10
        if ($DeniedValue -and @(Select-String -LiteralPath $errors -SimpleMatch $denialLog).Count -gt $denialsBefore) {
            if ([IdentityHotkeyWindows]::GetClipboardSequenceNumber() -ne $before) { throw 'Clipboard changed during the refused capture.' }
            if (Select-String -LiteralPath $errors,$log -SimpleMatch $DeniedValue) { throw 'The daemon logged the refused fixture value.' }
            return
        }
        if (@(Select-String -LiteralPath $log -SimpleMatch $copyLog).Count -le $copiesBefore) { continue }
        $observed = [IdentityHotkeyWindows]::GetClipboardSequenceNumber()
        if ($observed -eq $before) { continue }
        $block = [Windows.Forms.Clipboard]::GetText()
        if ([IdentityHotkeyWindows]::GetClipboardSequenceNumber() -ne $observed) { throw 'Clipboard changed while reading the hotkey result.' }
        $lines = $block -split '\r?\n'
        # Either marker identifies the test output even if the other marker or snapshot is malformed.
        if ($lines[0].StartsWith('[IDENTITY-CONTEXT-BLOCK:') -or $lines[-1].StartsWith('[IDENTITY-CONTEXT-BLOCK-END:')) {
            $Checkpoint.Value = $observed
        }
        if ($DeniedValue) { throw 'The hotkey copied a block for focused text containing a credential marker.' }
        if ($lines[0] -cnotmatch '^\[IDENTITY-CONTEXT-BLOCK: (slice_[0-9a-f]+)\]$') { throw 'Clipboard changed without receiving a context block.' }
        $end = "[IDENTITY-CONTEXT-BLOCK-END: $($Matches[1])]"
        if ($lines[-1] -cne $end -or $lines -cnotcontains "- Active Window: $Title" -or
            $lines -cnotcontains "- Active Application: $Application" -or $block.Length -gt 8000) {
            throw "Invalid context envelope, window, application or size for $Title."
        }
        return $lines
    } while ($timer.Elapsed.TotalSeconds -lt 5)
    if ($DeniedValue) { throw 'The daemon did not acknowledge the refused capture.' }
    throw "The hotkey did not copy a context block for $Title."
}

function Assert-ProjectBlock($Lines, $Case) {
    $other = $cases | Where-Object { $_.name -ne $Case.name }
    if ($Lines -cnotcontains "- Active Profile: $($Case.name)" -or $Lines -cnotcontains "  - $($Case.rule)" -or
        $Lines -cnotcontains "  - $($Case.note)" -or $Lines -ccontains "  - $($other.rule)" -or $Lines -ccontains "  - $($other.note)") {
        throw "Wrong profile, guardrail or memory on the clipboard for $($Case.title)."
    }
}

function Start-TerminalFixture([string]$TitleMarker) {
    # Request a private console even when Windows Terminal is the default host.
    $console = Join-Path $env:SystemRoot 'System32\conhost.exe'
    $cmd = Join-Path $env:SystemRoot 'System32\cmd.exe'
    if ($TitleMarker -notmatch '^[A-Za-z0-9 -]+$') { throw 'Unexpected characters in the terminal fixture title.' }
    $arguments = '"' + $cmd + '" /d /q /c "title ' + $TitleMarker + '&timeout /t 60 /nobreak >nul"'
    Start-Process -FilePath $console -ArgumentList $arguments -WindowStyle Normal -PassThru
}

function Start-EdgeFixture([string]$WorkDir, [string]$TitleMarker) {
    $edge = @(${env:ProgramFiles(x86)}, $env:ProgramFiles, $env:LOCALAPPDATA) |
        Where-Object { $_ } |
        ForEach-Object { Join-Path $_ 'Microsoft\Edge\Application\msedge.exe' } |
        Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
        Select-Object -First 1
    if (-not $edge) { throw 'The browser hotkey check requires Microsoft Edge.' }

    $profile = (New-Item -ItemType Directory -Path (Join-Path $WorkDir 'edge-profile') -ErrorAction Stop).FullName
    $page = Join-Path $WorkDir 'browser-fixture.html'
    $title = [Net.WebUtility]::HtmlEncode($TitleMarker)
    [IO.File]::WriteAllText($page, "<!doctype html><meta charset=utf-8><title>$title</title><p>Identity hotkey fixture</p>")
    $uri = [Uri]::new($page).AbsoluteUri
    # A fresh profile prevents Edge from handing the page to an existing browser process.
    $arguments = @("--user-data-dir=`"$profile`"", '--no-first-run', '--no-default-browser-check',
        '--disable-background-mode', '--disable-background-networking', "--app=`"$uri`"")
    return Start-Process -FilePath $edge -ArgumentList $arguments -PassThru -WindowStyle Normal -ErrorAction Stop
}

function Wait-FixtureWindow([Diagnostics.Process]$Process, [string]$TitleMarker) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        [Windows.Forms.Application]::DoEvents()
        $Process.Refresh()
        if ($Process.HasExited) { throw "The application exited before opening its test window for $TitleMarker." }
        $owner = $Process
        # Windows can report the console client as the window owner instead of conhost.
        if ($Process.ProcessName -eq 'conhost' -and $Process.MainWindowHandle -eq [IntPtr]::Zero) {
            $child = Get-CimInstance Win32_Process -Filter "ParentProcessId = $($Process.Id) AND Name = 'cmd.exe'"
            if ($child) { $owner = Get-Process -Id $child.ProcessId }
        }
        try {
            if ($owner.MainWindowHandle -ne [IntPtr]::Zero -and $owner.MainWindowTitle.Contains($TitleMarker)) {
                return @{ Handle=$owner.MainWindowHandle; Title=$owner.MainWindowTitle; Application=$owner.ProcessName.ToLowerInvariant() }
            }
        } finally {
            if ($owner -ne $Process) { $owner.Dispose() }
        }
        Start-Sleep -Milliseconds 50
    } while ($timer.Elapsed.TotalSeconds -lt 15)
    throw "The application did not open its test window for $TitleMarker."
}

function Stop-FixtureProcess([Diagnostics.Process]$Process) {
    try {
        if (-not $Process.HasExited) {
            # Close only the tree rooted at the isolated process this test launched.
            & "$env:SystemRoot\System32\taskkill.exe" /PID $Process.Id /T /F | Out-Null
            if (-not $Process.WaitForExit(5000)) { throw 'The hotkey fixture did not exit.' }
        }
    } finally {
        $Process.Dispose()
    }
}

$cases = @(
    @{ title='Orchard Annex Desk'; name='orchard-annex'; term='Kestrel'; rule='Use annex drawings only.'; note='Kestrel records use the cobalt latch.' }
    @{ title='Orchard North Desk'; name='orchard-north'; term='Juniper'; rule='Use north drawings only.'; note='Juniper records use the amber spindle.' }
)
$missTitle = 'Orchard South Desk'
$parent = (Resolve-Path -LiteralPath ([IO.Path]::GetTempPath())).ProviderPath
$workDir = Join-Path $parent ('identity-hotkey-' + [guid]::NewGuid().ToString('N'))
$process = $null
$form = $null
$originalRuntime = $env:IDENTITY_EMBEDDING_RUNTIME
$previousWindow = [IdentityHotkeyWindows]::GetForegroundWindow()
$fixtureProcess = (Get-Process -Id $PID).ProcessName.ToLowerInvariant()
$checkpoint = $null
New-Item -ItemType Directory -Path $workDir | Out-Null
try {
    $env:IDENTITY_EMBEDDING_RUNTIME = 'hash'
    $profiles = foreach ($case in $cases) {
        @{ name=$case.name; window_filters=@($case.title); guardrails=@($case.rule); memory_query_terms=@($case.term) }
    }
    $profiles[0].window_filters += ' '  # A blank filter must not claim North or South.
    [IO.File]::WriteAllText((Join-Path $workDir 'projects.json'), (ConvertTo-Json -InputObject $profiles -Depth 4))
    foreach ($case in $cases) { Invoke-Identity @('ingest','--source','manual','--content',$case.note) }
    Invoke-Identity @('process-once','--limit','2')
    Invoke-Identity @('promote-once','--limit','2')

    $form = New-Object Windows.Forms.Form
    $form.Text = $cases[0].title
    $form.Width = 380
    $form.Height = 110
    $editor = New-Object Windows.Forms.TextBox
    $editor.Dock = 'Fill'
    $editor.Multiline = $true
    $editor.Text = 'Synthetic editor for the Identity hotkey check'
    $form.Controls.Add($editor)
    $form.Show()
    [IdentityHotkeyWindows]::ActivateWindow($form.Handle)
    $form.Activate()
    if ([IdentityHotkeyWindows]::GetForegroundWindow() -ne $form.Handle) { throw 'Could not activate the test editor.' }

    $socket = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    try { $socket.Start(); $addr = "127.0.0.1:$($socket.LocalEndpoint.Port)" } finally { $socket.Stop() }
    $log = Join-Path $workDir 'startup.log'
    $errors = Join-Path $workDir 'startup-errors.log'
    # Only the two pre-promoted notes belong in the searched ledger, even when the desktop is idle.
    $arguments = @('--root', ('"' + $workDir + '"'), 'start', '--addr', $addr, '--process-limit', '0', '--promote-limit', '0', '--activity-interval-ms', '600000')
    $process = Start-Process -FilePath $exe -ArgumentList $arguments -WindowStyle Hidden -PassThru -RedirectStandardOutput $log -RedirectStandardError $errors
    $ready = $false
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        [Windows.Forms.Application]::DoEvents()
        if ($process.HasExited) { throw "Test daemon exited with code $($process.ExitCode)." }
        if (Select-String -Quiet -LiteralPath $errors -SimpleMatch 'failed to start global hotkey') {
            throw 'The test daemon could not register Ctrl+Shift+I.'
        }
        if (Select-String -Quiet -LiteralPath $log -SimpleMatch "global hotkey listener started on combo 'ctrl+shift+i' (paste=false)") {
            try { $ready = (Invoke-RestMethod -Uri "http://$addr/health" -TimeoutSec 1).status -eq 'ok' } catch { }
        }
        Start-Sleep -Milliseconds 30
    } while (-not $ready -and $timer.Elapsed.TotalSeconds -lt 10)
    if (-not $ready) { throw 'The test daemon did not register the hotkey and answer /health.' }

    # Save the original text without flattening a rich clipboard or clearing an unrelated later copy.
    $sequence = [IdentityHotkeyWindows]::GetClipboardSequenceNumber()
    $original = [Windows.Forms.Clipboard]::GetDataObject()
    $textFormats = @('Text','UnicodeText','OEMText','Locale',[Windows.Forms.DataFormats]::StringFormat)
    if ($original -and @($original.GetFormats($false) | Where-Object { $_ -notin $textFormats }).Count) {
        throw 'This test can restore plain text only. The clipboard has been left intact.'
    }
    $originalText = [Windows.Forms.Clipboard]::GetText()
    if ([IdentityHotkeyWindows]::GetClipboardSequenceNumber() -ne $sequence) { throw 'Clipboard changed during setup.' }
    $checkpoint = $sequence

    foreach ($case in $cases) {
        $form.Text = $case.title
        $lines = Read-HotkeyBlock $form.Handle $case.title $fixtureProcess ([ref]$checkpoint)
        Assert-ProjectBlock $lines $case
        if ($CheckApplications -and $lines -cnotcontains "- Focused Control: $($editor.Text)") {
            throw 'The focused editor text was missing from the clipboard block.'
        }
        Write-Output "$($case.title) matched $($case.name) and copied its guardrail and memory."
    }
    $ordinaryText = $editor.Text
    $deniedValue = 'identity-synthetic-field-value'
    $editor.Text = "api_key=$deniedValue"
    Read-HotkeyBlock $form.Handle $form.Text $fixtureProcess ([ref]$checkpoint) -DeniedValue $deniedValue
    $editor.Text = $ordinaryText
    Write-Output 'The hotkey refused a credential marker in an ordinary text box and preserved the clipboard.'

    $form.Text = $missTitle
    $lines = Read-HotkeyBlock $form.Handle $missTitle $fixtureProcess ([ref]$checkpoint)
    if ($lines -match '^- (Active Profile|Guardrails):' -or
        [Array]::IndexOf($lines, '- Relevant Local Context:') -ne ($lines.Count - 3) -or
        $lines[-2] -cne '  - No matching local context found.') {
        throw "An unmatched title received project context."
    }
    Write-Output "$missTitle matched no profile and copied no project memory."
    if ($CheckApplications) {
        $editor.Multiline = $false
        $editor.UseSystemPasswordChar = $true
        $editor.Text = 'Synthetic masked text for the Identity test'
        $lines = Read-HotkeyBlock $form.Handle $missTitle $fixtureProcess ([ref]$checkpoint)
        if ($lines -cmatch '^- Focused Control:' -or $lines -cmatch [regex]::Escape($editor.Text)) {
            throw 'The clipboard included content from a password control.'
        }
        Write-Output 'The editor supplied ordinary focused text and omitted password-control text.'

        foreach ($surface in 'terminal', 'browser') {
            $case = if ($surface -eq 'terminal') { $cases[0] } else { $cases[1] }
            $marker = "$($case.title) " + [guid]::NewGuid().ToString('N')
            $app = if ($surface -eq 'terminal') { Start-TerminalFixture $marker } else { Start-EdgeFixture $workDir $marker }
            $window = $null
            try {
                $window = Wait-FixtureWindow $app $marker
                $lines = Read-HotkeyBlock $window.Handle $window.Title $window.Application ([ref]$checkpoint)
                Assert-ProjectBlock $lines $case
                Write-Output "The $surface ($($window.Application)) copied its window title, $($case.name) guardrail and memory."
            } finally {
                if ($window -and [IdentityHotkeyWindows]::GetForegroundWindow() -eq $window.Handle) {
                    [IdentityHotkeyWindows]::ActivateWindow($form.Handle)
                }
                Stop-FixtureProcess $app
            }
        }
    }
} finally {
    try {
        if ($process) {
            if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
            $process.Dispose()
        }
        if ($null -ne $checkpoint -and $checkpoint -ne $sequence -and [IdentityHotkeyWindows]::GetClipboardSequenceNumber() -eq $checkpoint) {
            if ($originalText.Length) { [Windows.Forms.Clipboard]::SetText($originalText) } else { [Windows.Forms.Clipboard]::Clear() }
        }
    } finally {
        if ($form) {
            if ([IdentityHotkeyWindows]::GetForegroundWindow() -eq $form.Handle -and $previousWindow -ne [IntPtr]::Zero) {
                [void][IdentityHotkeyWindows]::SetForegroundWindow($previousWindow)
            }
            $form.Dispose()
        }
        $env:IDENTITY_EMBEDDING_RUNTIME = $originalRuntime
        $resolved = (Resolve-Path -LiteralPath $workDir).ProviderPath
        if ($resolved -ne $workDir -or (Split-Path -Parent $resolved) -ne $parent.TrimEnd('\')) { throw 'Unexpected test directory.' }
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
