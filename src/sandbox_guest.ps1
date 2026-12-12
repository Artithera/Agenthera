# Runs inside Windows Sandbox only. No host shell evaluates model input.
$ErrorActionPreference = 'Stop'
$stdout = 'C:\AgentheraResults\stdout.bin'
$stderr = 'C:\AgentheraResults\stderr.bin'
$status = 'C:\AgentheraResults\status.bin'
$code = 125
$limit = 32768
$p = $null
$outFile = $null
$errFile = $null
try {
    $request = Get-Content -LiteralPath 'C:\AgentheraControl\request.json' -Raw -Encoding UTF8 | ConvertFrom-Json
    if (!(Test-Path -LiteralPath ([string]$request.program) -PathType Leaf)) {
        throw "Executable unavailable in the isolated Windows guest: $($request.program). Host-installed tools are not inherited. Use a supported guest system executable or an explicitly provided workspace-relative .exe with its dependencies. For HTML rendering use the screenshot tool; do not retry this unavailable executable."
    }
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = [string]$request.program
    $info.Arguments = [string]$request.arguments
    $info.WorkingDirectory = [string]$request.cwd
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $p = New-Object System.Diagnostics.Process
    $p.StartInfo = $info
    if (!$p.Start()) { throw 'Guest process did not start.' }
    $p.StandardInput.Close()
    $outFile = [System.IO.File]::Open($stdout, 'Truncate', 'Write', 'ReadWrite')
    $errFile = [System.IO.File]::Open($stderr, 'Truncate', 'Write', 'ReadWrite')
    $streams = @($p.StandardOutput.BaseStream, $p.StandardError.BaseStream)
    $files = @($outFile, $errFile)
    $buffers = @([byte[]]::new(4096), [byte[]]::new(4096))
    $tasks = @($streams[0].ReadAsync($buffers[0], 0, 4096), $streams[1].ReadAsync($buffers[1], 0, 4096))
    $done = @($false, $false)
    while (!$done[0] -or !$done[1]) {
        for ($i = 0; $i -lt 2; $i++) {
            if ($done[$i] -or !$tasks[$i].IsCompleted) { continue }
            $n = $tasks[$i].GetAwaiter().GetResult()
            if ($n -eq 0) { $done[$i] = $true; continue }
            $keep = [int][Math]::Min($n, [Math]::Max(0, $limit - $files[$i].Length))
            if ($keep -gt 0) { $files[$i].Write($buffers[$i], 0, $keep); $files[$i].Flush() }
            $tasks[$i] = $streams[$i].ReadAsync($buffers[$i], 0, 4096)
        }
        Start-Sleep -Milliseconds 20
    }
    $p.WaitForExit()
    $code = $p.ExitCode
} catch {
    if ($errFile) { $errFile.Dispose(); $errFile = $null }
    try {
        $message = [string]$_
        if ($message.Length -gt 4096) { $message = $message.Substring(0,4096) }
        $errorBytes = [System.Text.Encoding]::UTF8.GetBytes("Guest execution failed: $message")
        $errorRelay = [System.IO.File]::Open($stderr, 'Truncate', 'Write', 'ReadWrite')
        try { $errorRelay.Write($errorBytes, 0, $errorBytes.Length); $errorRelay.Flush() }
        finally { $errorRelay.Dispose() }
    } catch {}
    $code = 125
} finally {
    if ($outFile) { $outFile.Dispose() }
    if ($errFile) { $errFile.Dispose() }
    if ($p) { $p.Dispose() }
}
# The launcher exit status is not the guest command's exit status. Publish
# completion only after stdout/stderr are closed, using the pinned relay.
$completion = [System.Text.Encoding]::ASCII.GetBytes($code.ToString([System.Globalization.CultureInfo]::InvariantCulture) + "`n")
$completionFile = [System.IO.File]::Open($status, 'Truncate', 'Write', 'ReadWrite')
try { $completionFile.Write($completion, 0, $completion.Length); $completionFile.Flush() }
finally { $completionFile.Dispose() }
exit $code
