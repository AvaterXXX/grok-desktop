param([switch]$SkipBuild, [switch]$InstallLocal)
$ErrorActionPreference = 'Stop'
$nativeRoot = Split-Path -Parent $PSScriptRoot
$projectRoot = Split-Path -Parent $nativeRoot
if (-not $SkipBuild) {
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'build-native.ps1') build --release --offline
    if ($LASTEXITCODE -ne 0) { throw 'Native release build failed.' }
}
$version = (Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $projectRoot 'package.json') | ConvertFrom-Json).version
$executable = Join-Path $nativeRoot 'target/release/grok-native.exe'
if (-not (Test-Path -LiteralPath $executable)) { throw 'Release executable is missing.' }
if ((Get-Item -LiteralPath $executable).VersionInfo.ProductVersion -ne $version) { throw 'Release executable version does not match package.json.' }
$name = "grok-desktop-native-$version-preview-$(Get-Date -Format yyyyMMdd-HHmmss)"
$destination = Join-Path $nativeRoot "dist/$name"
New-Item -ItemType Directory -Path $destination | Out-Null
Copy-Item -LiteralPath $executable -Destination (Join-Path $destination 'grok-native.exe')
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$installation = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
$redistRoot = Join-Path $installation 'VC/Redist/MSVC'
$runtime = Get-ChildItem -LiteralPath $redistRoot -Directory | Where-Object Name -Match '^\d' | Sort-Object Name -Descending | ForEach-Object {
    Get-ChildItem -Path (Join-Path $_.FullName 'x64/Microsoft.VC*.CRT/vcruntime140.dll') -ErrorAction SilentlyContinue
} | Select-Object -First 1
if (-not $runtime) { throw 'The redistributable VCRUNTIME140.dll is missing from Visual Studio.' }
Copy-Item -LiteralPath $runtime.FullName -Destination (Join-Path $destination 'vcruntime140.dll')
Copy-Item -LiteralPath (Join-Path $projectRoot 'LICENSE') -Destination (Join-Path $destination 'LICENSE')
Copy-Item -LiteralPath (Join-Path $nativeRoot 'PAGE_PARITY.md') -Destination (Join-Path $destination 'PAGE_PARITY.md')
@'
Grok Desktop - native migration preview

Extract this archive to a regular Windows folder, such as
%LOCALAPPDATA%\Programs\Grok Desktop Native, and run grok-native.exe there.
Executables that inherit a low integrity label from a checkout cannot write to
the normal Grok session and settings directories.

The application uses the installed Grok CLI and the existing session and
configuration files. It includes the UI, icons and wallpapers.

This is a migration preview. PAGE_PARITY.md records remaining verification and
behavior gaps. It is not yet designated as the full replacement for the Electron app.
'@ | Set-Content -LiteralPath (Join-Path $destination 'README.txt') -Encoding UTF8
# Check the files that will ship, including embedded Rust panic paths and UTF-16 resources.
$profilePath = [Environment]::GetFolderPath('UserProfile')
if ($profilePath) {
    $prefixes = @($profilePath, $profilePath.Replace('\', '/'), $profilePath.Replace('\', '\\'))
    $binary = [Text.Encoding]::GetEncoding(28591)
    $patterns = foreach ($encoding in @([Text.Encoding]::UTF8, [Text.Encoding]::Unicode)) {
        foreach ($prefix in $prefixes) { $binary.GetString($encoding.GetBytes($prefix)) }
    }
    foreach ($file in Get-ChildItem -LiteralPath $destination -File) {
        $data = $binary.GetString([IO.File]::ReadAllBytes($file.FullName))
        foreach ($pattern in $patterns) {
            if ($data.IndexOf($pattern, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw "Local user profile found in $($file.Name). Check release path remapping."
            }
        }
    }
}
$archive = "$destination.zip"
Compress-Archive -LiteralPath $destination -DestinationPath $archive -CompressionLevel Optimal
$hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
"$hash  $([IO.Path]::GetFileName($archive))" | Set-Content -LiteralPath "$archive.sha256" -Encoding ASCII
Write-Output $archive
if ($InstallLocal) {
    $localAppData = [Environment]::GetFolderPath('LocalApplicationData')
    if (-not $localAppData) { throw 'The Windows local application data directory is unavailable.' }
    $programs = Join-Path $localAppData 'Programs/Grok Desktop Native'
    # Extract new files so the executable inherits the user's program directory permissions.
    Expand-Archive -LiteralPath $archive -DestinationPath $programs
    $installedExecutable = Join-Path $programs "$name/grok-native.exe"
    Write-Output (Get-Item -LiteralPath $installedExecutable).FullName
}
