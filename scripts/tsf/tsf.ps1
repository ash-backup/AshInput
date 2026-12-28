[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet('Smoke', 'Install', 'Uninstall', 'Verify', 'VerifyRemoved')]
    [string]$Action,
    [string]$Dll,
    [switch]$PauseForDebugger
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$clsid = '{F5DFA1B0-B81B-4262-A889-376B19C90620}'
$profile = '{2ECC7D02-69C3-4137-BD1C-86CC66BC2317}'
$keyboard = '{34745C63-B2F0-4784-8B67-5E12C8701A31}'

function Get-DllArchitecture([string]$Path) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw 'Missing DOS header' }
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550) { throw 'Missing PE signature' }
        $machine = $reader.ReadUInt16()
        $reader.BaseStream.Position += 16
        if (-not ($reader.ReadUInt16() -band 0x2000)) { throw 'PE file is not a DLL' }
        switch ($machine) {
            0x014c { return 'X86' }
            0x8664 { return 'X64' }
            0xaa64 { return 'Arm64' }
            default { throw ('Unsupported PE machine 0x{0:X4}' -f $machine) }
        }
    } finally { $reader.Dispose() }
}

function Assert-TsfRegistration([bool]$Installed, [string]$Path) {
    $server = "SOFTWARE\Classes\CLSID\$clsid\InprocServer32"
    $key = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($server)
    try {
        if ($Installed) {
            if ($null -eq $key -or $key.GetValue('') -ne $Path) {
                throw "HKLM\$server must point to $Path"
            }
            if ($key.GetValue('ThreadingModel') -ne 'Apartment') { throw 'Expected ThreadingModel=Apartment' }
        } elseif ($null -ne $key -and ($null -ne $key.GetValue('') -or $null -ne $key.GetValue('ThreadingModel'))) {
            throw "COM registration values remain in HKLM\$server"
        }
    } finally { if ($null -ne $key) { $key.Dispose() } }

    # WOW64 redirects COM classes. Windows shares the TSF registration.
    $shared = $Installed
    if (-not $Installed -and [Environment]::Is64BitOperatingSystem) {
        $other = if ([Environment]::Is64BitProcess) { 'Registry32' } else { 'Registry64' }
        $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey('LocalMachine', $other)
        try {
            $key = $base.OpenSubKey($server)
            try { $shared = $null -ne $key -and [bool]$key.GetValue('') }
            finally { if ($null -ne $key) { $key.Dispose() } }
        } finally { $base.Dispose() }
    }

    $tip = "SOFTWARE\Microsoft\CTF\TIP\$clsid"
    foreach ($name in @("$tip\LanguageProfile\0x00000804\$profile", "$tip\Category\Category\$keyboard\$clsid",
                         "$tip\Category\Item\$clsid\$keyboard")) {
        $key = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($name)
        try {
            if (($null -ne $key) -ne $shared) {
                throw "Expected present=$shared for HKLM\$name"
            }
        } finally { if ($null -ne $key) { $key.Dispose() } }
    }
    Write-Output "PASS installed=$Installed sharedTsf=$shared CLSID=$clsid zh-CN=$profile keyboard=$keyboard"
}

$stage = 'path'
try {
    if (-not $Dll) { $Dll = Join-Path $PSScriptRoot '..\..\target\debug\pinyin_tsf.dll' }
    $path = (Get-Item -LiteralPath $Dll).FullName
    $stage = 'PE architecture'
    $arch = Get-DllArchitecture $path
    $process = [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString()
    if ($arch -ne $process) {
        throw "DLL=$arch PowerShell=$process. Use matching PowerShell (System32 for native, SysWOW64 for x86)."
    }
    Write-Output "$Action $arch $path"
    if ($Action -in 'Install', 'Uninstall') {
        $stage = 'administrator permission'
        $principal = [Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent())
        if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
            throw 'Machine-wide TSF registration requires elevated PowerShell. Smoke and Verify need no elevation.'
        }
    }
    if ($Action -notin 'Verify', 'VerifyRemoved') {
        $stage = 'load probe'
        Add-Type -Path (Join-Path $PSScriptRoot 'ComProbe.cs')
        $stage = 'COM'
        if ($PauseForDebugger) {
            Read-Host "Attach native debugger to powershell.exe PID $PID, then press Enter" | Out-Null
        }
        [PinyinTsfProbe]::Run($path, $Action, [guid]$clsid)
    }
    if ($Action -ne 'Smoke') {
        $stage = 'registry verification'
        Assert-TsfRegistration ($Action -in 'Install', 'Verify') $path
    }
    exit 0
} catch {
    [Console]::Error.WriteLine("FAIL $Action stage=$stage $($_.Exception.GetBaseException().Message)")
    exit 1
}
