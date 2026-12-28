[CmdletBinding()]
param(
    [switch]$ArchiveRunner,
    [switch]$PauseForDebugger,
    [ValidateSet('x86_64-pc-windows-msvc', 'i686-pc-windows-msvc')]
    [string]$Target
)
$ErrorActionPreference = 'Stop'
$buildArgs = @('build', '-p', 'pinyin-tsf', '--message-format=short')
if ($Target) { $buildArgs += @('--target', $Target) }
$buildTarget = if ($Target) { $Target } else { $env:CARGO_BUILD_TARGET }
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot '..\..\target' }
if ($buildTarget) { $targetDir = Join-Path $targetDir $buildTarget }
$probeHost = 'powershell.exe'
if ($buildTarget -eq 'i686-pc-windows-msvc' -and [Environment]::Is64BitOperatingSystem) {
    $probeHost = Join-Path $env:windir 'SysWOW64\WindowsPowerShell\v1.0\powershell.exe'
} elseif ($buildTarget -eq 'x86_64-pc-windows-msvc' -and -not [Environment]::Is64BitProcess) {
    $probeHost = Join-Path $env:windir 'Sysnative\WindowsPowerShell\v1.0\powershell.exe'
}
$previousPath = $env:Path
$previousCargo = $env:AGENTCREW_REAL_CARGO
$previousNode = $env:ELECTRON_RUN_AS_NODE
try {
    # Opt-in fallback for the AgentCrew traceHelper shim defect.
    if ($ArchiveRunner) {
        $shim = (Get-Command crew-build.exe -CommandType Application).Source
        $install = (Resolve-Path -LiteralPath (Join-Path (Split-Path $shim) '..\..\..\..\..\..')).Path
        $electron = Join-Path $install 'AgentCrew Studio.exe'
        $runner = Join-Path $install 'resources\app.asar\dist-electron\electron\buildQueue\runner.js'
        $rustup = Join-Path $env:USERPROFILE '.cargo\bin\rustup.exe'
        $native = & $rustup which --toolchain 1.89.0 cargo
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $native -PathType Leaf)) {
            throw 'Rust 1.89.0 toolchain could not be located.'
        }
        $env:AGENTCREW_REAL_CARGO = $native
        $env:Path = "$(Split-Path $native);$env:Path"
        $env:ELECTRON_RUN_AS_NODE = '1'
        function cargo { & $electron $runner cargo @args | Out-Host }
        function Invoke-Probe { & $electron $runner crew-build '--' $probeHost @args | Out-Host }
    } elseif (Get-Command crew-build.exe -CommandType Application -ErrorAction SilentlyContinue) {
        function Invoke-Probe { & crew-build.exe '--' $probeHost @args | Out-Host }
    } else {
        function Invoke-Probe { & $probeHost @args }
    }

    cargo @buildArgs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $probe = @('-NoProfile', '-STA', '-File', (Join-Path $PSScriptRoot 'tsf.ps1'), '-Action', 'Smoke',
               '-Dll', (Join-Path $targetDir 'debug\pinyin_tsf.dll'))
    if ($PauseForDebugger) { $probe += '-PauseForDebugger' }
    Invoke-Probe @probe
    exit $LASTEXITCODE
} finally {
    $env:Path = $previousPath
    $env:AGENTCREW_REAL_CARGO = $previousCargo
    $env:ELECTRON_RUN_AS_NODE = $previousNode
}
