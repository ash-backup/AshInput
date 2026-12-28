[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$Candidate,
    [Parameter(Mandatory)][string]$Innounp
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$Setup = (Resolve-Path -LiteralPath $Setup).Path
$Candidate = (Resolve-Path -LiteralPath $Candidate).Path
$Innounp = (Get-Command $Innounp -CommandType Application).Source

function Get-Sha256([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

$setupHash = Get-Sha256 $Setup
$setupName = Split-Path $Setup -Leaf
$engineUpdate = $setupName -like '*-Engine-Update.exe'
if ((Get-Content -LiteralPath "$Setup.sha256" -Raw).TrimEnd() -cne "$setupHash  $setupName") {
    throw 'Installer checksum sidecar differs from the installer.'
}

$tempRoot = (Resolve-Path -LiteralPath ([IO.Path]::GetTempPath())).Path
$tempName = 'pinyin-payload-' + [guid]::NewGuid().ToString('N')
$stage = (New-Item -ItemType Directory -Path (Join-Path $tempRoot $tempName)).FullName
try {
    & $Innounp -x -q -b -y "-d$stage" $Setup | Out-Null
    if ($LASTEXITCODE) { throw "Innounp extraction failed ($LASTEXITCODE)." }
    $app = Join-Path $stage '{app}'
    $manifest = Join-Path $Candidate 'artifacts.sha256'
    $config = Get-Content -LiteralPath (Join-Path $Candidate 'build-config.json') -Raw | ConvertFrom-Json
    $hasReleaseVersion = [bool]$config.PSObject.Properties['release_version']
    $workerName = if ($hasReleaseVersion) { "pinyin-engine-worker-v1-$($config.release_version).exe" }
    $versioned = $hasReleaseVersion -and [version]$config.release_version -ge [version]'0.1.7'
    $prefix = if ($versioned) { "$($config.release_version)/" } else { '' }
    $entries = @(
        foreach ($line in [IO.File]::ReadAllLines($manifest)) {
            if ($line -cnotmatch '^(?<hash>[a-f0-9]{64})  (?<path>[^\\:]+)$' -or
                $Matches.path -match '(^|/)\.\.?(/|$)|^/') {
                throw "Invalid artifact manifest entry: $line"
            }
            $relative = $Matches.path -creplace '^x86_64-pc-windows-msvc/', 'x64/' -creplace '^i686-pc-windows-msvc/', 'x86/'
            $worker = $relative.EndsWith('/pinyin-engine-worker.exe', [StringComparison]::Ordinal)
            if ($engineUpdate -and !$worker) { continue }
            if ($worker) {
                if (!$workerName) { throw 'Engine worker requires a candidate release version.' }
                $relative = $relative -creplace 'pinyin-engine-worker\.exe$', $workerName
            } else {
                $relative = $prefix + $relative
            }
            [pscustomobject]@{ Path = $relative; Hash = $Matches.hash }
        }
        if (!$engineUpdate) {
            foreach ($name in @('artifacts.sha256', 'source-files.sha256', 'build-config.json')) {
                [pscustomobject]@{ Path = $prefix + $name; Hash = Get-Sha256 (Join-Path $Candidate $name) }
            }
        }
    )
    foreach ($entry in $entries) {
        if ((Get-Sha256 (Join-Path $app $entry.Path)) -cne $entry.Hash) {
            throw "Installer payload differs from candidate: $($entry.Path)"
        }
    }
    $paths = @(Get-ChildItem -LiteralPath $app -Recurse -Force -File | ForEach-Object {
        $_.FullName.Substring($app.Length + 1).Replace('\', '/')
    })
    if (Compare-Object @($entries.Path) $paths -CaseSensitive) {
        throw 'Installer payload file list differs from the candidate manifest.'
    }

    $rules = [IO.File]::ReadAllLines((Join-Path $stage 'install_script.iss'))
    if ($rules -cnotcontains 'ArchitecturesAllowed=x64os or x86os' -or
        $rules -cnotcontains 'ArchitecturesInstallIn64BitMode=x64os') {
        throw 'Unexpected installer architecture configuration.'
    }
    $registration = @($rules | Where-Object { $_ -match '^Source: .+\\pinyin_tsf\.dll";' })
    $x64 = @($registration | Where-Object { $_ -match '\\x64\\pinyin_tsf\.dll"; DestDir: "\{app\}\\x64"; Check: "Is64BitInstallMode"; Flags:.*\bregserver\b' -and $_ -match '\b64bit\b' -and $_ -notmatch '\b32bit\b' })
    $x86 = @($registration | Where-Object { $_ -match '\\x86\\pinyin_tsf\.dll"; DestDir: "\{app\}\\x86"; Flags:.*\bregserver\b' -and $_ -match '\b32bit\b' -and $_ -notmatch '\b64bit\b' })
    $activation = @($rules | Where-Object { $_ -match 'AfterInstall: "ActivateRelease"' })
    if ($engineUpdate -and ($registration.Count -ne 0 -or $activation.Count -ne 0 -or $paths.Count -ne 2)) {
        throw 'The engine update must contain only the two workers and must not register TSF.'
    }
    if ($versioned -and !$engineUpdate) {
        $base = [regex]::Escape('{app}\' + $config.release_version + '\')
        $x64 = @($registration | Where-Object { $_ -match ('DestDir: "' + $base + 'x64"; Check: "Is64BitInstallMode"; Flags:.*\bonlyifdoesntexist\b') })
        $x86 = @($registration | Where-Object { $_ -match ('DestDir: "' + $base + 'x86"; Flags:.*\bonlyifdoesntexist\b') })
        if ($activation.Count -ne 1 -or ($rules -match 'Flags:.*\b(restartreplace|regserver)\b')) {
            throw 'Expected direct activation without deferred replacement or registration.'
        }
    }
    if (!$engineUpdate -and ($registration.Count -ne 2 -or $x64.Count -ne 1 -or $x86.Count -ne 1)) {
        throw 'Unexpected dual-architecture TSF registration rules.'
    }
    $version = (Get-Item -LiteralPath $Setup).VersionInfo.FileVersion.Trim()
    $appVersions = @($rules | Where-Object { $_ -match '^AppVersion=' })
    if ($appVersions.Count -ne 1) { throw 'Expected one AppVersion in the installer.' }
    $appVersion = $appVersions[0].Substring(11)
    if ($hasReleaseVersion -and ($config.release_version -cne $appVersion -or
        (!$engineUpdate -and $config.source_manifest_sha256 -cne (Get-Sha256 (Join-Path $app ($prefix + 'source-files.sha256')))))) {
        throw 'The settings version or build ID differs from the installer payload.'
    }
    if ($appVersion -cne $version -and "$appVersion.0" -cne $version) {
        throw "Installer file version $version differs from AppVersion $appVersion."
    }

    [pscustomobject]@{
        Setup = $Setup
        Version = $appVersion
        SHA256 = $setupHash
        Signature = (Get-AuthenticodeSignature -LiteralPath $Setup).Status.ToString()
        VerifiedFiles = $paths.Count
        ArtifactManifestSHA256 = Get-Sha256 $manifest
        RegistrationRules = $registration + $activation
    }
} finally {
    $resolved = (Resolve-Path -LiteralPath $stage).Path
    if ((Split-Path -Parent $resolved) -ieq $tempRoot -and (Split-Path -Leaf $resolved) -ceq $tempName) {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
