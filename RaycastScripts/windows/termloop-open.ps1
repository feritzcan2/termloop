#!/usr/bin/env powershell

# @raycast.schemaVersion 1
# @raycast.title TermLoop Open
# @raycast.mode compact
# @raycast.platform windows
# @raycast.packageName TermLoop
# @raycast.icon ../../clients/desktop/src/assets/termloop-main-icon.png
# @raycast.description Open the latest Windows desktop build from this checkout without rebuilding.
# @raycast.needsConfirmation false

function Open-TermLoopDesktop {
    $ErrorActionPreference = 'Stop'
    $checkout = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../..'))
    $appDirectory = Join-Path $checkout 'clients/desktop/out/win-unpacked'
    $appPath = Join-Path $appDirectory 'TermLoop Next.exe'

    if (-not (Test-Path -LiteralPath $appPath -PathType Leaf)) {
        throw "TermLoop Windows build not found: $appPath. Run TermLoop Build first."
    }

    # A second launch hands off to the running instance, which focuses its
    # window and exits, so an immediate exit is only a failure when this build
    # was not already running in this Windows session.
    $sessionId = [System.Diagnostics.Process]::GetCurrentProcess().SessionId
    $running = @(Get-Process -Name 'TermLoop Next' -ErrorAction SilentlyContinue | Where-Object {
        $_.Path -eq $appPath -and $_.SessionId -eq $sessionId
    }).Count -gt 0

    $started = Start-Process -FilePath $appPath -WorkingDirectory $appDirectory -PassThru
    if ($running) {
        Write-Output 'TermLoop is already running; focused its window.'
        return
    }
    if ($started.WaitForExit(1500)) {
        throw "TermLoop exited immediately (code $($started.ExitCode)). Another TermLoop installation may still be running."
    }
    Write-Output "TermLoop opened (PID $($started.Id))."
}

if ($MyInvocation.InvocationName -ne '.') {
    try {
        Open-TermLoopDesktop
        exit 0
    } catch {
        Write-Output $_.Exception.Message
        exit 1
    }
}
