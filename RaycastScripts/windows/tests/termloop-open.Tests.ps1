. (Join-Path $PSScriptRoot '../termloop-open.ps1')

Describe 'TermLoop Windows open latest build' {
    BeforeEach {
        $script:exists = $true
        $script:exits = $false
        $script:running = @()
        $script:started = [pscustomobject]@{ Id = 42; ExitCode = 0; Waited = $false }
        $script:started | Add-Member ScriptMethod WaitForExit {
            param($timeout)
            $this.Waited = $true
            return $script:exits
        }
        Mock Test-Path { $script:exists }
        Mock Get-Process { $script:running }
        Mock Start-Process { $script:started }
    }

    It 'starts the packaged executable without building' {
        $output = Open-TermLoopDesktop
        $output | Should Be 'TermLoop opened (PID 42).'
        Assert-MockCalled Start-Process -Times 1 -Exactly -Scope It -ParameterFilter {
            $FilePath -like '*\clients\desktop\out\win-unpacked\TermLoop Next.exe' -and
            $WorkingDirectory -eq (Split-Path -Parent $FilePath) -and $PassThru
        }
        $script:started.Waited | Should Be $true
    }

    It 'reports a missing build instead of launching' {
        $script:exists = $false
        { Open-TermLoopDesktop } | Should Throw 'Run TermLoop Build first'
        Assert-MockCalled Start-Process -Times 0 -Exactly -Scope It
    }

    It 'reports an immediate exit when this build was not running' {
        $script:exits = $true
        { Open-TermLoopDesktop } | Should Throw 'TermLoop exited immediately'
    }

    It 'focuses the running build instead of failing on its hand-off exit' {
        $appPath = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../../../clients/desktop/out/win-unpacked/TermLoop Next.exe'))
        $script:running = @([pscustomobject]@{
            Path = $appPath
            SessionId = [System.Diagnostics.Process]::GetCurrentProcess().SessionId
        })
        $script:exits = $true
        $output = Open-TermLoopDesktop
        $output | Should Be 'TermLoop is already running; focused its window.'
        Assert-MockCalled Start-Process -Times 1 -Exactly -Scope It
    }

    It 'ignores the same executable in another Windows session' {
        $appPath = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../../../clients/desktop/out/win-unpacked/TermLoop Next.exe'))
        $script:running = @([pscustomobject]@{ Path = $appPath; SessionId = -1 })
        $script:exits = $true
        { Open-TermLoopDesktop } | Should Throw 'TermLoop exited immediately'
    }
}
