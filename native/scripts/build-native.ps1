$ErrorActionPreference = 'Stop'
$nativeRoot = Split-Path -Parent $PSScriptRoot
$cargoArguments = @($args)
$action = 'build'
if ($cargoArguments.Count -gt 0 -and $cargoArguments[0] -in @('build', 'test', 'check')) {
    $action = $cargoArguments[0]
    $cargoArguments = @($cargoArguments | Select-Object -Skip 1)
}
if (-not (Get-Command cl.exe -ErrorAction SilentlyContinue)) {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
    if (-not (Test-Path -LiteralPath $vswhere)) { throw 'Visual Studio Build Tools with C++ support is required.' }
    $installation = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (-not $installation) { throw 'No Visual Studio C++ toolchain found.' }
    $vcvars = Join-Path $installation 'VC/Auxiliary/Build/vcvars64.bat'
    $environmentLines = & cmd.exe /d /s /c "call `"$vcvars`" >nul && set"
    if ($LASTEXITCODE -ne 0) { throw 'Could not initialize Visual Studio C++ tools.' }
    foreach ($line in $environmentLines) {
        $at = $line.IndexOf('=')
        if ($at -gt 0) { [Environment]::SetEnvironmentVariable($line.Substring(0, $at), $line.Substring($at + 1), 'Process') }
    }
}
$env:PATH = "$(Join-Path $env:USERPROFILE '.cargo/bin');$env:PATH"
$tempDirectory = Join-Path $nativeRoot 'target/cl-tmp'
New-Item -ItemType Directory -Path $tempDirectory -Force | Out-Null
$env:TMP = $tempDirectory
$env:TEMP = $tempDirectory
# Rust embeds source paths in panic locations, including paths inside Cargo dependencies.
# Apply these to the whole release graph, not only the desktop crate.
if ($cargoArguments -contains '--release') {
    $separator = [char]31
    $flags = @()
    if ($env:CARGO_ENCODED_RUSTFLAGS) { $flags += $env:CARGO_ENCODED_RUSTFLAGS.Split($separator) }
    elseif ($env:RUSTFLAGS) { $flags += @($env:RUSTFLAGS -split '\s+' | Where-Object { $_ }) }
    $roots = @(
        @($env:USERPROFILE, '/home/builder'),
        @($env:RUSTUP_HOME, '/rustup'),
        @($env:CARGO_HOME, '/cargo'),
        @((Split-Path -Parent $nativeRoot), '/grok-desktop')
    )
    foreach ($entry in $roots) {
        if (-not $entry[0]) { continue }
        $source = [IO.Path]::GetFullPath($entry[0])
        $flags += "--remap-path-prefix=$source=$($entry[1])"
        $flags += "--remap-path-prefix=$($source.Replace('\', '/'))=$($entry[1])"
    }
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join $separator
}
$cargoOverride = & (Join-Path $PSScriptRoot 'prepare-gpui.ps1') -Offline:(($cargoArguments -contains '--offline') -or ($cargoArguments -contains '--frozen'))
& cargo --config $cargoOverride $action --manifest-path (Join-Path $nativeRoot 'Cargo.toml') @cargoArguments
exit $LASTEXITCODE
