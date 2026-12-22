param([switch]$Offline)
$ErrorActionPreference = 'Stop'
$nativeRoot = Split-Path -Parent $PSScriptRoot
$projectRoot = Split-Path -Parent $nativeRoot
$version = '0.2.2'
$checksum = '979b45cfa6ec723b6f42330915a1b3769b930d02b2d505f9697f8ca602bee707'
$patch = Join-Path $nativeRoot 'patches/gpui-content-zoom.patch'
$patchId = (Get-FileHash -LiteralPath $patch -Algorithm SHA256).Hash.Substring(0, 16).ToLowerInvariant()
$stage = Join-Path $nativeRoot "target/gpui-$patchId"
$relativePackage = "native/target/gpui-$patchId/gpui-$version"
$config = Join-Path $stage 'cargo-override.toml'
if (Test-Path -LiteralPath $config -PathType Leaf) { return $config }

$stageLock = [System.Threading.Mutex]::new($false, "Local\GrokNativeGpui-$patchId")
$locked = $false
try {
    try { $locked = $stageLock.WaitOne([TimeSpan]::FromSeconds(45)) }
    catch [System.Threading.AbandonedMutexException] { $locked = $true }
    if (-not $locked) { throw 'Timed out waiting for the GPUI patch to be prepared.' }
    if (Test-Path -LiteralPath $config -PathType Leaf) { return $config }

    $cargoRoot = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $archivePattern = Join-Path $cargoRoot "registry/cache/*/gpui-$version.crate"
    $archives = Get-Item -Path $archivePattern -ErrorAction SilentlyContinue
    if (-not $archives) {
        $fetchArgs = @('fetch', '--quiet', '--manifest-path', (Join-Path $nativeRoot 'Cargo.toml'))
        if ($Offline) { $fetchArgs += '--offline' }
        & cargo @fetchArgs
        if ($LASTEXITCODE -ne 0) { throw 'Could not fetch the pinned GPUI dependency.' }
        $archives = Get-Item -Path $archivePattern -ErrorAction SilentlyContinue
    }
    $archive = $archives | Where-Object { (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash -eq $checksum } | Select-Object -First 1
    if (-not $archive) { throw "The official GPUI $version archive is missing or has the wrong checksum." }

    New-Item -ItemType Directory -Path $stage -Force | Out-Null
    & tar.exe -xf $archive.FullName -C $stage
    if ($LASTEXITCODE -ne 0) { throw 'Could not unpack the pinned GPUI dependency.' }
    & git -C $projectRoot apply "--directory=$relativePackage" $patch
    if ($LASTEXITCODE -ne 0) { throw 'Could not apply the GPUI content zoom patch.' }

    $pathLiteral = (Join-Path $stage "gpui-$version") | ConvertTo-Json -Compress
    $pendingConfig = "$config.tmp"
    [IO.File]::WriteAllText($pendingConfig, "paths = [$pathLiteral]`n")
    Move-Item -LiteralPath $pendingConfig -Destination $config
    $config
} finally {
    if ($locked) { $stageLock.ReleaseMutex() }
    $stageLock.Dispose()
}
