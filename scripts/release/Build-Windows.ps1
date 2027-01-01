[CmdletBinding()]
param(
    [string]$Version,
    [string]$Iscc = 'ISCC.exe',
    [string]$CargoTargetDirectory,
    [string]$ReuseSettingsFrom,
    [switch]$Offline,
    [switch]$NoBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
$toolchain = '1.89.0'
$targets = @('x86_64-pc-windows-msvc', 'i686-pc-windows-msvc')
$packages = @('pinyin-tsf', 'pinyin-settings', 'pinyin-engine')
$binaries = @('pinyin_tsf.dll', 'pinyin-settings.exe', 'pinyin-engine-worker.exe')
$data = @(
    'LICENSE',
    'data/lexicon.tsv', 'data/README.md', 'data/CC-BY-SA-4.0.txt', 'data/Apache-2.0.txt',
    'data/english/words.tsv', 'data/english/README.md', 'data/english/LICENSE-CC-BY-SA-4.0.txt',
    'data/handwriting/mmah.bin', 'data/handwriting/README.md',
    'data/handwriting/LICENSE-APL.txt', 'data/handwriting/LICENSE-LGPL.txt',
    'data/rare/components.tsv', 'data/rare/README.md', 'data/rare/manifest.json',
    'data/rare/LICENSE-Apache-2.0.txt', 'data/rare/LICENSE-Unicode.txt'
)
$utf8 = [Text.UTF8Encoding]::new($false)
$lf = [string][char]10

function Get-Sha256([string]$Path) {
    (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}

function Write-Lines([string]$Path, [string[]]$Lines) {
    [IO.File]::WriteAllText($Path, ($Lines -join $lf) + $lf, $utf8)
}

function Get-RelativeFiles([string]$Base, [string[]]$Folders) {
    foreach ($folder in $Folders) {
        $path = Join-Path $Base $folder
        if (Test-Path -LiteralPath $path) {
            Get-ChildItem -LiteralPath $path -Recurse -Force -File | ForEach-Object {
                $_.FullName.Substring($Base.Length + 1).Replace('\', '/')
            }
        }
    }
}

function Get-Manifest([string]$Base, [string[]]$Files) {
    [Array]::Sort($Files, [StringComparer]::Ordinal)
    foreach ($file in $Files) { "$(Get-Sha256 (Join-Path $Base $file))  $file" }
}

function Get-SourceManifest {
    $sources = @('Cargo.toml', 'Cargo.lock', 'LICENSE') + @(Get-RelativeFiles $root @('crates', 'data', '.cargo', 'scripts/release/licenses'))
    $sources += @(foreach ($name in @('rust-toolchain', 'rust-toolchain.toml')) {
        if (Test-Path -LiteralPath (Join-Path $root $name)) { $name }
    })
    Get-Manifest $root $sources
}

function Assert-Binary([string]$Path, [int]$Machine, [bool]$Dll) {
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($Path))
    try {
        if ($reader.ReadUInt16() -ne 0x5a4d) { throw "Invalid DOS header: $Path" }
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne $Machine) {
            throw "Unexpected machine: $Path"
        }
        $reader.BaseStream.Position += 16
        if ([bool]($reader.ReadUInt16() -band 0x2000) -ne $Dll) { throw "Unexpected PE type: $Path" }
    } finally { $reader.Dispose() }
}

function Get-ArtifactManifest([string]$Base) {
    $notices = @(Get-RelativeFiles $Base @('licenses'))
    if (!$notices.Count) { throw 'Third-party notices are missing.' }
    $files = $data + $notices
    foreach ($target in $targets) {
        $machine = if ($target.StartsWith('x86_64')) { 0x8664 } else { 0x014c }
        foreach ($binary in $binaries) {
            $file = "$target/$binary"
            Assert-Binary (Join-Path $Base $file) $machine ($binary.EndsWith('.dll'))
            $files += $file
        }
    }
    Get-Manifest $Base $files
}

function Invoke-ReleaseCargo {
    & $script:releaseCargo @args
    if ($LASTEXITCODE) { throw "Cargo failed ($LASTEXITCODE): $($args -join ' ')" }
}

function Copy-ThirdPartyLicenses([string]$Base, [string]$NativeCargo, [string[]]$Flags) {
    $licenseRoot = (New-Item -ItemType Directory (Join-Path $Base 'licenses')).FullName
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $registries = @(Get-ChildItem -LiteralPath (Join-Path $cargoHome 'registry/src') -Directory)
    $details = @(foreach ($target in $targets) {
        Invoke-ReleaseCargo tree @Flags --target $target -p pinyin-tsf -p pinyin-settings --edges normal --prefix none --format 'LICENSE|{p}|{l}'
    })
    $dependencies = @{}
    foreach ($line in $details) {
        if ($line -match '^LICENSE\|([\w-]+) v([^ |]+)(?: \(proc-macro\))?\|(.+?)(?: \(\*\))?$') {
            $dependencies["$($Matches[1])-$($Matches[2])"] = $Matches[3]
        }
    }
    if (!$dependencies.Count) { throw 'Cargo returned no third-party license records.' }
    $index = foreach ($crate in ($dependencies.Keys | Sort-Object)) {
        $sources = @($registries | ForEach-Object { Join-Path $_.FullName $crate } |
            Where-Object { Test-Path -LiteralPath $_ -PathType Container })
        if ($sources.Count -ne 1) { throw "Expected one Cargo registry source directory for $crate." }
        $notices = @(Get-ChildItem -LiteralPath $sources[0] -File | Where-Object {
            $_.Name -match '^(license|licence|copying|copyright|notice|unlicense)([-._]|$)'
        })
        if (!$notices.Count -and $crate -in @('webview2-com-0.38.2', 'webview2-com-sys-0.38.2', 'webview2-com-macros-0.8.1')) {
            # These crates omit the workspace MIT file from their published archives.
            $notices = @(Get-Item -LiteralPath (Join-Path $PSScriptRoot 'licenses/webview2-rs-MIT.txt'))
        }
        if (!$notices.Count) { throw "No shipped license or notice found for $crate." }
        $destination = (New-Item -ItemType Directory (Join-Path $licenseRoot $crate)).FullName
        foreach ($notice in $notices) { Copy-Item -LiteralPath $notice.FullName -Destination $destination }
        "$crate  $($dependencies[$crate])"
    }
    Write-Lines (Join-Path $licenseRoot 'Rust-dependencies.txt') $index
    $rustDocs = Join-Path (Split-Path (Split-Path $NativeCargo)) 'share/doc/rust'
    foreach ($notice in @('COPYRIGHT.html', 'COPYRIGHT-library.html')) {
        Copy-Item -LiteralPath (Join-Path $rustDocs $notice) -Destination (Join-Path $licenseRoot "Rust-$notice")
    }
}

function Assert-Candidate([string]$Base, [string]$SourceHash) {
    $sourceFile = Join-Path $Base 'source-files.sha256'
    $config = Get-Content -LiteralPath (Join-Path $Base 'build-config.json') -Raw | ConvertFrom-Json
    if ((Get-Sha256 $sourceFile) -ne $SourceHash -or $config.source_manifest_sha256 -ne $SourceHash -or
        $config.cargo -ne $toolchain -or $config.rustc -ne $toolchain -or $config.profile -ne 'release' -or
        !$config.locked -or !$config.incremental -or ($config.targets -join '|') -ne ($targets -join '|') -or
        ($config.packages -join '|') -ne ($packages -join '|')) {
        throw "Frozen candidate has a different source or build configuration: $Base"
    }
    $expected = [IO.File]::ReadAllLines((Join-Path $Base 'artifacts.sha256'))
    if (($expected -join $lf) -cne ((Get-ArtifactManifest $Base) -join $lf)) {
        throw "Frozen candidate artifact verification failed: $Base"
    }
    # A build runner or stale cache must not silently strip the identity
    # reported by the loaded TIP. Older settings-only donors lack this field.
    if ($config.PSObject.Properties['release_version']) {
        $identity = "$($config.release_version)+$($SourceHash.Substring(0, 12))"
        foreach ($target in $targets) {
            $bytes = [IO.File]::ReadAllBytes((Join-Path $Base "$target/pinyin_tsf.dll"))
            if (![Text.Encoding]::ASCII.GetString($bytes).Contains($identity)) {
                throw "Missing embedded release identity $identity in $target/pinyin_tsf.dll"
            }
        }
    }
    foreach ($file in $data) {
        if ((Get-Sha256 (Join-Path $Base $file)) -ne (Get-Sha256 (Join-Path $root $file))) {
            throw "Frozen data file differs from current source: $file"
        }
    }
}

$oldEnvironment = @{}
$environmentNames = @('PINYIN_RELEASE', 'CARGO_TARGET_DIR', 'CARGO_PROFILE_RELEASE_INCREMENTAL', 'AGENTCREW_ALLOW_ISOLATED_TARGET',
    'AGENTCREW_BUILD_RUNNER', 'AGENTCREW_REAL_CARGO', 'PATH')
foreach ($name in $environmentNames) { $oldEnvironment[$name] = [Environment]::GetEnvironmentVariable($name) }
$mutex = [Threading.Mutex]::new($false, 'Local\PinyinInput-Windows-Release')
$held = $false
$stage = $null
Push-Location -LiteralPath $root
try {
    try { $held = $mutex.WaitOne([TimeSpan]::FromMinutes(15)) }
    catch [Threading.AbandonedMutexException] { $held = $true }
    if (!$held) { throw 'Another release operation still holds the release lock.' }
    if (!$Version) {
        $match = Select-String -LiteralPath 'Cargo.toml' -Pattern '^version\s*=\s*"([^"]+)"'
        $Version = $match.Matches[0].Groups[1].Value
    }
    if ($Version -notmatch '^(0|[1-9][0-9]{0,4})(\.(0|[1-9][0-9]{0,4})){2,3}$' -or
        @($Version.Split('.') | Where-Object { [int]$_ -gt 65535 }).Count) {
        throw 'Use a Windows version with three or four numeric components (0 through 65535).'
    }
    $compiler = (Get-Command $Iscc -CommandType Application).Source
    $source = @(Get-SourceManifest)
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        $digest = $sha.ComputeHash($utf8.GetBytes(($source -join $lf) + $lf))
        $fingerprint = ([BitConverter]::ToString($digest)).Replace('-', '').ToLowerInvariant()
    } finally { $sha.Dispose() }
    $short = $fingerprint.Substring(0, 12)
    $shared = (New-Item -ItemType Directory -Force -Path 'tmp/shared-release-candidates').FullName
    $candidate = Join-Path $shared $short
    if (Test-Path -LiteralPath $candidate) {
        Assert-Candidate $candidate $fingerprint
        $frozen = Get-Content -LiteralPath (Join-Path $candidate 'build-config.json') -Raw | ConvertFrom-Json
        if ($frozen.release_version -cne $Version) {
            throw "This candidate already embeds version $($frozen.release_version). Update the workspace version before releasing different binaries."
        }
        Write-Host "Reusing shared Release $short"
    } else {
        if ($NoBuild) { throw "No matching frozen Release for $fingerprint." }
        $reusedSettings = $null
        if ($ReuseSettingsFrom) {
            $reusedSettings = (Resolve-Path -LiteralPath $ReuseSettingsFrom).Path
            if ((Split-Path -Parent $reusedSettings) -ine $shared) {
                throw 'Settings reuse requires a candidate from the shared Release directory.'
            }
            $reuseManifest = Join-Path $reusedSettings 'source-files.sha256'
            Assert-Candidate $reusedSettings (Get-Sha256 $reuseManifest)
            $tsfSource = '^[a-f0-9]{64}  crates/pinyin-tsf/src/'
            $oldInputs = [IO.File]::ReadAllLines($reuseManifest) | Where-Object { $_ -notmatch $tsfSource }
            $newInputs = $source | Where-Object { $_ -notmatch $tsfSource }
            if (($oldInputs -join $lf) -cne ($newInputs -join $lf)) {
                throw 'Settings reuse is limited to TSF source changes. Other build inputs differ.'
            }
            Write-Host "Reusing both settings executables from $(Split-Path -Leaf $reusedSettings)"
        }
        $rustup = (Get-Command rustup.exe -CommandType Application).Source
        $nativeCargo = & $rustup which --toolchain $toolchain cargo
        if ($LASTEXITCODE -or !(Test-Path -LiteralPath $nativeCargo -PathType Leaf)) {
            throw "Rust $toolchain and both Windows MSVC targets must be installed."
        }
        if ($env:AGENTCREW_BUILD_SHIM_DIR) {
            $script:releaseCargo = Join-Path $env:AGENTCREW_BUILD_SHIM_DIR 'cargo.exe'
            $env:AGENTCREW_REAL_CARGO = $nativeCargo
            $env:Path = "$(Split-Path $nativeCargo);$env:Path"
            if ($env:AGENTCREW_BUILD_RUNNER -like '*app.asar.unpacked*') {
                $env:AGENTCREW_BUILD_RUNNER = $env:AGENTCREW_BUILD_RUNNER.Replace('app.asar.unpacked', 'app.asar')
            }
            $env:AGENTCREW_ALLOW_ISOLATED_TARGET = '1'
        } else {
            $script:releaseCargo = $nativeCargo
            $env:Path = "$(Split-Path $nativeCargo);$env:Path"
        }
        if (!$CargoTargetDirectory) { $CargoTargetDirectory = 'target/windows-release' }
        $env:CARGO_TARGET_DIR = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($CargoTargetDirectory)
        $env:CARGO_PROFILE_RELEASE_INCREMENTAL = 'true'
        $env:PINYIN_RELEASE = "$Version+$short"
        $flags = @('--locked')
        if ($Offline) { $flags += '--offline' }
        $buildPackages = @('pinyin-tsf', 'pinyin-engine')
        $packageFlags = @('-p', 'pinyin-tsf', '-p', 'pinyin-engine')
        if (!$reusedSettings) {
            $buildPackages += 'pinyin-settings'
            $packageFlags += @('-p', 'pinyin-settings')
        }
        foreach ($target in $targets) {
            Invoke-ReleaseCargo build --release @flags @packageFlags --target $target --message-format=short
        }

        $stage = (New-Item -ItemType Directory (Join-Path $shared ('.pending-' + [guid]::NewGuid().ToString('N')))).FullName
        foreach ($target in $targets) {
            $dir = (New-Item -ItemType Directory (Join-Path $stage $target)).FullName
            foreach ($binary in $binaries) {
                $path = if ($reusedSettings -and $binary -eq 'pinyin-settings.exe') {
                    Join-Path $reusedSettings "$target/$binary"
                } else {
                    Join-Path $env:CARGO_TARGET_DIR "$target/release/$binary"
                }
                Copy-Item -LiteralPath $path -Destination $dir
            }
        }
        foreach ($file in $data) {
            $path = Join-Path $stage $file
            New-Item -ItemType Directory -Force (Split-Path $path) | Out-Null
            Copy-Item -LiteralPath (Join-Path $root $file) -Destination $path
        }
        Copy-ThirdPartyLicenses $stage $nativeCargo $flags
        if (($source -join $lf) -cne ((Get-SourceManifest) -join $lf)) {
            throw 'Source changed during the build. Re-run from a stable checkout.'
        }
        $commit = $null
        if ((Test-Path -LiteralPath '.git') -and (Get-Command git -ErrorAction SilentlyContinue)) {
            $head = & git rev-parse --verify HEAD
            if (!$LASTEXITCODE) { $commit = $head }
        }
        Write-Lines (Join-Path $stage 'source-files.sha256') $source
        Write-Lines (Join-Path $stage 'artifacts.sha256') @(Get-ArtifactManifest $stage)
        $settingsOrigin = if ($reusedSettings) { Split-Path -Leaf $reusedSettings } else { $null }
        Write-Lines (Join-Path $stage 'build-config.json') @(([ordered]@{
            release_version = $Version; source_manifest_sha256 = $fingerprint; git_head = $commit; cargo = $toolchain; rustc = $toolchain
            profile = 'release'; locked = $true; incremental = $true; targets = $targets; packages = $packages
            built_packages = $buildPackages; settings_reused_from = $settingsOrigin
        } | ConvertTo-Json))
        Assert-Candidate $stage $fingerprint
        Move-Item -LiteralPath $stage -Destination $candidate
        $stage = $null
        Write-Host "Frozen shared Release $short"
    }

    $output = (New-Item -ItemType Directory -Force -Path "dist/windows/$Version/$short").FullName
    $setupName = "AshInput-$Version-Windows-Setup.exe"
    $updateName = "AshInput-$Version-Engine-Update.exe"
    $stage = (New-Item -ItemType Directory (Join-Path $output ('.pending-' + [guid]::NewGuid().ToString('N')))).FullName
    $installerScript = Join-Path $PSScriptRoot 'Windows.iss'
    $installerFlags = @("/DBuildVersion=$Version", "/DCandidateDirectory=$candidate", "/O$stage")
    & $compiler @installerFlags $installerScript
    if ($LASTEXITCODE) { throw "ISCC failed ($LASTEXITCODE)." }
    & $compiler @installerFlags '/DEngineUpdate=1' $installerScript
    if ($LASTEXITCODE) { throw "ISCC engine update failed ($LASTEXITCODE)." }
    $setup = Join-Path $output $setupName
    $update = Join-Path $output $updateName
    $newSetup = Join-Path $stage $setupName
    $newUpdate = Join-Path $stage $updateName
    $setupHash = Get-Sha256 $newSetup
    $updateHash = Get-Sha256 $newUpdate
    Move-Item -LiteralPath $newSetup -Destination $setup -Force
    Move-Item -LiteralPath $newUpdate -Destination $update -Force
    Write-Lines "$setup.sha256" @("$setupHash  $setupName")
    Write-Lines "$update.sha256" @("$updateHash  $updateName")
    [pscustomobject]@{
        Version = $Version
        Installer = $setup
        SHA256 = $setupHash
        EngineUpdate = $update
        EngineUpdateSHA256 = $updateHash
        Candidate = $candidate
        SourceSHA256 = $fingerprint
        ArtifactsSHA256 = Get-Sha256 (Join-Path $candidate 'artifacts.sha256')
    }
} finally {
    if ($stage -and (Test-Path -LiteralPath $stage)) {
        $resolved = (Resolve-Path -LiteralPath $stage).Path
        if ($resolved.StartsWith($root + '\', [StringComparison]::OrdinalIgnoreCase) -and
            (Split-Path $resolved -Leaf) -match '^\.pending-[0-9a-f]{32}$') {
            Remove-Item -LiteralPath $resolved -Recurse -Force
        }
    }
    foreach ($name in $environmentNames) { [Environment]::SetEnvironmentVariable($name, $oldEnvironment[$name]) }
    if ($held) { $mutex.ReleaseMutex() }
    $mutex.Dispose()
    Pop-Location
}
