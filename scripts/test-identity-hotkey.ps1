# Run on an interactive Windows desktop with an empty or plain-text clipboard.
param([string]$IdentitydPath = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target\release\identityd.exe'))

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not (Test-Path -LiteralPath $IdentitydPath -PathType Leaf)) {
    throw 'Build the default daemon with cargo build --locked --release -p identityd --target-dir target.'
}
$exe = (Resolve-Path -LiteralPath $IdentitydPath).ProviderPath
Add-Type -AssemblyName System.Windows.Forms
if (-not ('IdentityHotkeySmoke' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class IdentityHotkeySmoke {
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, IntPtr pid);
    [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] private static extern bool AttachThreadInput(uint source, uint target, bool attach);
    [DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber();
    [DllImport("user32.dll")] private static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
    public static void ActivateEditor(IntPtr editor) {
        if (SetForegroundWindow(editor)) return;
        uint foreground = GetWindowThreadProcessId(GetForegroundWindow(), IntPtr.Zero);
        uint current = GetCurrentThreadId();
        if (foreground == 0 || foreground == current || !AttachThreadInput(current, foreground, true)) return;
        try { SetForegroundWindow(editor); }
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

function Read-HotkeyBlock([string]$Title, [ref]$Checkpoint) {
    $form.Text = $Title
    # Service the fixture's native WM_GETTEXT requests, and allow the listener's 300ms debounce.
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        [Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 10
    } while ($timer.ElapsedMilliseconds -lt 350)
    if ([IdentityHotkeySmoke]::GetForegroundWindow() -ne $form.Handle) {
        throw 'The fixture is not the foreground window. No hotkey was sent.'
    }

    $before = [IdentityHotkeySmoke]::GetClipboardSequenceNumber()
    if ($before -ne $Checkpoint.Value) { throw 'Clipboard changed between hotkey checks.' }
    $copyLog = 'hotkey triggered: compiled context copied to clipboard'
    $copiesBefore = @(Select-String -LiteralPath $log -SimpleMatch $copyLog).Count
    [IdentityHotkeySmoke]::PressHotkey()
    $timer.Restart()
    do {
        [Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 10
        if (@(Select-String -LiteralPath $log -SimpleMatch $copyLog).Count -le $copiesBefore) { continue }
        $observed = [IdentityHotkeySmoke]::GetClipboardSequenceNumber()
        if ($observed -eq $before) { continue }
        $block = [Windows.Forms.Clipboard]::GetText()
        if ([IdentityHotkeySmoke]::GetClipboardSequenceNumber() -ne $observed) { throw 'Clipboard changed while reading the hotkey result.' }
        $lines = $block -split '\r?\n'
        # Either marker identifies the test output even if the other marker or snapshot is malformed.
        if ($lines[0].StartsWith('[IDENTITY-CONTEXT-BLOCK:') -or $lines[-1].StartsWith('[IDENTITY-CONTEXT-BLOCK-END:')) {
            $Checkpoint.Value = $observed
        }
        if ($lines[0] -cnotmatch '^\[IDENTITY-CONTEXT-BLOCK: (slice_[0-9a-f]+)\]$') { throw 'Clipboard changed without receiving a context block.' }
        $end = "[IDENTITY-CONTEXT-BLOCK-END: $($Matches[1])]"
        if ($lines[-1] -cne $end -or $lines -cnotcontains "- Active Window: $Title" -or
            $lines -cnotcontains "- Active Application: $fixtureProcess" -or $block.Length -gt 8000) {
            throw "Invalid context envelope, window, application or size for $Title."
        }
        return $lines
    } while ($timer.Elapsed.TotalSeconds -lt 5)
    throw "The hotkey did not copy a context block for $Title."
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
$previousWindow = [IdentityHotkeySmoke]::GetForegroundWindow()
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
    [IdentityHotkeySmoke]::ActivateEditor($form.Handle)
    $form.Activate()
    if ([IdentityHotkeySmoke]::GetForegroundWindow() -ne $form.Handle) { throw 'Could not activate the test editor.' }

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
    $sequence = [IdentityHotkeySmoke]::GetClipboardSequenceNumber()
    $original = [Windows.Forms.Clipboard]::GetDataObject()
    $textFormats = @('Text','UnicodeText','OEMText','Locale',[Windows.Forms.DataFormats]::StringFormat)
    if ($original -and @($original.GetFormats($false) | Where-Object { $_ -notin $textFormats }).Count) {
        throw 'This test can restore plain text only. The clipboard has been left intact.'
    }
    $originalText = [Windows.Forms.Clipboard]::GetText()
    if ([IdentityHotkeySmoke]::GetClipboardSequenceNumber() -ne $sequence) { throw 'Clipboard changed during setup.' }
    $checkpoint = $sequence

    foreach ($case in $cases) {
        $lines = Read-HotkeyBlock $case.title ([ref]$checkpoint)
        $other = $cases | Where-Object { $_.name -ne $case.name }
        if ($lines -cnotcontains "- Active Profile: $($case.name)" -or $lines -cnotcontains "  - $($case.rule)" -or
            $lines -cnotcontains "  - $($case.note)" -or $lines -ccontains "  - $($other.rule)" -or $lines -ccontains "  - $($other.note)") {
            throw "Wrong profile, guardrail or memory on the clipboard for $($case.title)."
        }
        Write-Output "$($case.title) matched $($case.name) and copied its guardrail and memory."
    }
    $lines = Read-HotkeyBlock $missTitle ([ref]$checkpoint)
    if ($lines -match '^- (Active Profile|Guardrails):' -or
        [Array]::IndexOf($lines, '- Relevant Local Context:') -ne ($lines.Count - 3) -or
        $lines[-2] -cne '  - No matching local context found.') {
        throw "An unmatched title received project context."
    }
    Write-Output "$missTitle matched no profile and copied no project memory."
} finally {
    try {
        if ($process) {
            if (-not $process.HasExited) { $process.Kill(); $process.WaitForExit() }
            $process.Dispose()
        }
        if ($null -ne $checkpoint -and $checkpoint -ne $sequence -and [IdentityHotkeySmoke]::GetClipboardSequenceNumber() -eq $checkpoint) {
            if ($originalText.Length) { [Windows.Forms.Clipboard]::SetText($originalText) } else { [Windows.Forms.Clipboard]::Clear() }
        }
    } finally {
        if ($form) {
            if ([IdentityHotkeySmoke]::GetForegroundWindow() -eq $form.Handle -and $previousWindow -ne [IntPtr]::Zero) {
                [void][IdentityHotkeySmoke]::SetForegroundWindow($previousWindow)
            }
            $form.Dispose()
        }
        $env:IDENTITY_EMBEDDING_RUNTIME = $originalRuntime
        $resolved = (Resolve-Path -LiteralPath $workDir).ProviderPath
        if ($resolved -ne $workDir -or (Split-Path -Parent $resolved) -ne $parent.TrimEnd('\')) { throw 'Unexpected test directory.' }
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
