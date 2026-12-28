[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$OlderSetup,
    [Parameter(Mandatory)][string]$ProfileFixture,
    [Parameter(Mandatory)][string]$LogDirectory
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$Setup = (Resolve-Path -LiteralPath $Setup).Path
$OlderSetup = (Resolve-Path -LiteralPath $OlderSetup).Path
$ProfileFixture = (Resolve-Path -LiteralPath $ProfileFixture).Path
$logs = (New-Item -ItemType Directory -Force $LogDirectory).FullName
$result = [ordered]@{ setup=$Setup; olderSetup=$OlderSetup; checks=@(); failure=$null }
$root = Join-Path $env:ProgramFiles 'PinyinInput\Release'
$debugRoot = Join-Path $env:ProgramFiles 'PinyinInput\Debug'
$profile = Join-Path $env:LOCALAPPDATA 'PinyinInput\profiles'
$clsid = '{F5DFA1B0-B81B-4262-A889-376B19C90620}'
$class = "SOFTWARE\Classes\CLSID\$clsid\InprocServer32"
$tip = "SOFTWARE\Microsoft\CTF\TIP\$clsid"
$setupKey = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{B5E87084-DC2E-4F89-AE88-1767095C98C2}_is1'
$probe = Join-Path $PSScriptRoot '../tsf/tsf.ps1'
$activationProbe = Join-Path $PSScriptRoot '../tsf/Test-ActiveProfile.ps1'
$native = Join-Path $env:windir 'System32\WindowsPowerShell\v1.0\powershell.exe'
$x86 = if ([Environment]::Is64BitOperatingSystem) {
    Join-Path $env:windir 'SysWOW64\WindowsPowerShell\v1.0\powershell.exe'
} else { $native }
$tsfHosts = @(@{hostPath=$x86; architecture='x86'})
if ([Environment]::Is64BitOperatingSystem) { $tsfHosts += @{hostPath=$native; architecture='x64'} }

function Invoke-Setup([string]$Path, [string]$Step) {
    $log = Join-Path $logs "$Step.log"
    $arguments = '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /RESTARTEXITCODE=3010 /LOG="' + $log + '"'
    $process = Start-Process -FilePath $Path -ArgumentList $arguments -WindowStyle Hidden -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "$Step returned $($process.ExitCode). See $log." }
}

function Get-ProfileHashes {
    Get-ChildItem -LiteralPath $profile -Filter 'profiles-?.json' -File | Sort-Object Name | ForEach-Object {
        "$($_.Name) $((Get-FileHash -LiteralPath $_.FullName).Hash)"
    }
}

function Assert-RegistryRemoved {
    $profileKey = "$tip\LanguageProfile\0x00000804\{2ECC7D02-69C3-4137-BD1C-86CC66BC2317}"
    $category = '{34745C63-B2F0-4784-8B67-5E12C8701A31}'
    $views = if ([Environment]::Is64BitOperatingSystem) { @('Registry64','Registry32') } else { @('Registry32') }
    foreach ($view in $views) {
        $key = [Microsoft.Win32.RegistryKey]::OpenBaseKey('LocalMachine', $view)
        try {
            foreach ($path in @($class, $profileKey, "$tip\Category\Category\$category\$clsid", "$tip\Category\Item\$clsid\$category")) {
                $registered = $key.OpenSubKey($path)
                if ($registered) {
                    $registered.Dispose()
                    throw "An existing TSF registration is present in $view at $path."
                }
            }
        } finally { $key.Dispose() }
    }
}

function Get-InstalledUninstaller {
    $path = (Get-ItemProperty -LiteralPath $setupKey).UninstallString.Trim('"')
    if ((Split-Path -Parent $path) -ine $root -or
        (Split-Path -Leaf $path) -inotmatch '^unins\d{3}\.exe$' -or
        !(Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "Unexpected uninstaller path: $path"
    }
    $path
}

function Get-ReleaseDirectory {
    $version = (Get-ItemProperty -LiteralPath $setupKey).DisplayVersion
    if ([version]$version -ge [version]'0.1.7') { return Join-Path $root $version }
    return $root
}

function Invoke-LockedUpgrade([string]$Step) {
    $release = Get-ReleaseDirectory
    $locks = @()
    try {
        foreach ($command in $tsfHosts) {
            foreach ($name in 'pinyin_tsf.dll','pinyin-settings.exe') {
                $file = Join-Path $release "$($command.architecture)/$name"
                $locks += [IO.File]::OpenRead($file)
            }
        }
        Invoke-Setup $Setup $Step
        $log = Join-Path $logs "$Step.log"
        if ((Select-String -LiteralPath $log -SimpleMatch -Quiet 'Uninstalling previous PinyinInput') -or
            @(Select-String -LiteralPath $log -Pattern 'Activated (AshInput|PinyinInput) TSF:').Count -ne $tsfHosts.Count) {
            throw "Expected immediate TSF activation while previous binaries are locked. See $log."
        }
    } finally {
        foreach ($stream in $locks) { $stream.Dispose() }
    }
}

function Confirm-Installed([version]$Expected) {
    $null = Get-InstalledUninstaller
    $configured = (Get-ItemProperty -LiteralPath $setupKey).DisplayVersion
    $display = [version]$configured
    if ($display.ToString() -ne $Expected.ToString(3) -and $display -ne $Expected) {
        throw "Unexpected installed version $display, expected $Expected."
    }
    $payloadCount = 0
    $release = Get-ReleaseDirectory
    foreach ($line in [IO.File]::ReadAllLines((Join-Path $release 'artifacts.sha256'))) {
        $hash, $relative = $line -split '  ', 2
        if ($relative.StartsWith('x86_64-pc-windows-msvc/')) {
            if (![Environment]::Is64BitOperatingSystem) { continue }
            $relative = $relative.Replace('x86_64-pc-windows-msvc/', 'x64/')
        } else {
            $relative = $relative.Replace('i686-pc-windows-msvc/', 'x86/')
        }
        $base = $release
        if ($relative.EndsWith('/pinyin-engine-worker.exe')) {
            $relative = $relative.Replace('pinyin-engine-worker.exe', "pinyin-engine-worker-v1-$configured.exe")
            $base = $root
        }
        if ((Get-FileHash -LiteralPath (Join-Path $base $relative)).Hash -ine $hash) {
            throw "Installed file hash differs from the payload manifest: $relative"
        }
        $payloadCount++
    }
    foreach ($command in $tsfHosts) {
        $dll = Join-Path $release "$($command.architecture)/pinyin_tsf.dll"
        & $command.hostPath -NoProfile -STA -File $probe -Action Verify -Dll $dll
        if ($LASTEXITCODE) { throw "Architecture registration failed for $dll" }
        & $command.hostPath -NoProfile -STA -File $activationProbe -Dll $dll
        if ($LASTEXITCODE) { throw "TSF activation failed for $dll" }
    }
    $result.checks += @{ test='installed-payload-and-registration'; version=$configured; verifiedFiles=$payloadCount }
}

try {
    $principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
    $result.elevated = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    $result.osBuild = [Environment]::OSVersion.Version.ToString()
    if (!$result.elevated) { throw 'Machine-wide lifecycle verification requires elevated PowerShell on a clean Windows test system.' }
    if (![Environment]::Is64BitProcess -and [Environment]::Is64BitOperatingSystem) {
        throw 'Run this check from native 64-bit PowerShell.'
    }
    Assert-RegistryRemoved
    if ((Test-Path -LiteralPath $root) -or (Test-Path -LiteralPath $debugRoot) -or
        (Test-Path -LiteralPath $profile)) {
        throw 'Use a clean test system with no Release or Debug installation and an empty profile.'
    }
    $older = [version](Get-Item -LiteralPath $OlderSetup).VersionInfo.FileVersion
    $new = [version](Get-Item -LiteralPath $Setup).VersionInfo.FileVersion
    if ($older -ge $new) { throw "Expected a baseline older than $new." }
    $fixtures = @(Get-ChildItem -LiteralPath $ProfileFixture -Filter 'profiles-?.json' -File)
    if (!$fixtures.Count) { throw 'Expected one or more profile snapshots.' }

    Invoke-Setup $OlderSetup '01-install'
    Confirm-Installed $older
    New-Item -ItemType Directory -Force -Path $profile | Out-Null
    foreach ($file in $fixtures) { Copy-Item -LiteralPath $file.FullName -Destination $profile }
    $before = (Get-ProfileHashes) -join '|'

    Invoke-LockedUpgrade '02-upgrade'
    Confirm-Installed $new
    Invoke-LockedUpgrade '02-repair'
    Confirm-Installed $new
    if (((Get-ProfileHashes) -join '|') -cne $before) { throw 'Upgrade changed the profile snapshots.' }
    $result.checks += @{ test='upgrade-preserves-accounts-and-dictionary'; snapshots=$before }

    foreach ($command in $tsfHosts) {
        $directory = Join-Path $debugRoot $command.architecture
        New-Item -ItemType Directory -Path $directory -Force | Out-Null
        Copy-Item -LiteralPath (Join-Path (Get-ReleaseDirectory) "$($command.architecture)/pinyin_tsf.dll") -Destination $directory
    }

    Invoke-Setup (Get-InstalledUninstaller) '03-uninstall'
    Assert-RegistryRemoved
    if ((Test-Path -LiteralPath $root) -and @(Get-ChildItem -LiteralPath $root -File -Force -Recurse).Count) {
        throw 'The installation directory still contains files after uninstall.'
    }
    if (((Get-ProfileHashes) -join '|') -cne $before) { throw 'Uninstall changed the profile snapshots.' }
    $result.checks += @{ test='uninstall-removes-registrations-and-preserves-accounts'; snapshots=$before }

    foreach ($command in $tsfHosts) {
        $dll = Join-Path $debugRoot "$($command.architecture)/pinyin_tsf.dll"
        & $command.hostPath -NoProfile -STA -File $probe -Action Install -Dll $dll
        if ($LASTEXITCODE) { throw "Could not register the Debug fixture at $dll" }
    }
    Invoke-Setup $Setup '04-debug-to-release'
    Confirm-Installed $new
    foreach ($command in $tsfHosts) {
        $dll = Join-Path $debugRoot "$($command.architecture)/pinyin_tsf.dll"
        Remove-Item -LiteralPath $dll
        [IO.Directory]::Delete((Split-Path -Parent $dll))
    }
    [IO.Directory]::Delete($debugRoot)
    Invoke-Setup (Get-InstalledUninstaller) '05-uninstall'
    Assert-RegistryRemoved
    if (((Get-ProfileHashes) -join '|') -cne $before) { throw 'Debug migration changed the profile snapshots.' }
    $result.checks += @{ test='debug-to-release-preserves-accounts-and-dictionary'; snapshots=$before }
} catch {
    $result.failure = $_.Exception.Message
    throw
} finally {
    $result | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $logs 'lifecycle.json') -Encoding UTF8
}
