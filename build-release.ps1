# Builds this VectorCraft (the user's own, based on ArtCraft's 0.24.1; see CHANGELOG.md) for
# Windows x64 into dist\<version>\: vectorcraft.exe and vectorcraft-cli.exe, each with a .sha256.
# Each version gets its own folder, so a build never touches a copy that's running, and older
# versions stay there to go back to. The version is [workspace.package] version in Cargo.toml.
#
# Then the Start menu shortcut "VectorCraft Own" is pointed at the new vectorcraft.exe: that
# shortcut is the local install. ArtCraft's VectorCraft (Program Files, its own shortcut and
# %APPDATA%\VectorCraft settings) is left alone; this build keeps its settings in
# %APPDATA%\VectorCraft Own and doesn't update from ArtCraft.
#
# As in packaging\windows\package.ps1, the C runtime is linked statically and the icon and version
# resource must be embedded. The source and Cargo paths are remapped so the executables don't
# contain the folders they were built in (Rust panic messages embed them).
#
#   .\build-release.ps1             build, copy into dist\<version>\, update the shortcut
#   .\build-release.ps1 -NoShortcut build and copy only
param([switch] $NoShortcut)
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$target = 'x86_64-pc-windows-msvc'
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$sep = [char]0x1f
$saved = @{}
foreach ($name in 'CARGO_ENCODED_RUSTFLAGS', 'VECTORCRAFT_REQUIRE_WINRES', 'VECTORCRAFT_BUILD_SHA', 'VECTORCRAFT_BUILD_DATE') {
    $saved[$name] = [Environment]::GetEnvironmentVariable($name)
}

Push-Location $root
try {
    $meta = cargo metadata --format-version 1 --no-deps | ConvertFrom-Json
    $cargoRoot = $meta.workspace_root
    $version = ($meta.packages | Where-Object name -eq 'vectorcraft').version
    if (-not $version) { throw 'could not read the vectorcraft version' }

    # Remap the folder both as written here and as Cargo spells it (Windows paths are
    # case-insensitive, but the remapping is not). CARGO_ENCODED_RUSTFLAGS with --target only
    # reaches the target's code, so build scripts and proc-macros build as usual.
    $flags = @('-C', 'target-feature=+crt-static', "--remap-path-prefix=$cargoHome=/cargo")
    foreach ($p in @($root, $cargoRoot) | Select-Object -Unique) { $flags += "--remap-path-prefix=$p=/vectorcraft" }
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join $sep
    $env:VECTORCRAFT_REQUIRE_WINRES = '1'
    $env:VECTORCRAFT_BUILD_SHA = (git rev-parse HEAD)
    $env:VECTORCRAFT_BUILD_DATE = (Get-Date).ToUniversalTime().ToString('yyyy-MM-dd')
    if (git status --porcelain --untracked-files=no) { Write-Warning 'uncommitted changes: the build records the last commit, not them' }

    cargo build --release --locked -p vectorcraft -p vectorcraft-cli --target $target
    if ($LASTEXITCODE -ne 0) { throw 'Build failed' }

    $bin = Join-Path $cargoRoot "target\$target\release"
    $out = Join-Path $root "dist\$version"
    New-Item -ItemType Directory -Force $out | Out-Null
    foreach ($exe in 'vectorcraft.exe', 'vectorcraft-cli.exe') {
        $dest = Join-Path $out $exe
        Copy-Item (Join-Path $bin $exe) $dest -Force
        $hash = (Get-FileHash $dest -Algorithm SHA256).Hash.ToLower()
        Set-Content -Path "$dest.sha256" -Value "$hash  $exe" -NoNewline -Encoding ascii
        Write-Host "$dest  $hash"
    }

    if (-not $NoShortcut) {
        $programs = [Environment]::GetFolderPath('Programs')
        $lnk = Join-Path $programs 'VectorCraft Own.lnk'
        $shell = New-Object -ComObject WScript.Shell
        $shortcut = $shell.CreateShortcut($lnk)
        $shortcut.TargetPath = Join-Path $out 'vectorcraft.exe'
        $shortcut.WorkingDirectory = $out
        $shortcut.IconLocation = "$(Join-Path $out 'vectorcraft.exe'),0"
        $shortcut.Description = "VectorCraft Own $version (based on 0.24.1)"
        $shortcut.Save()
        Write-Host "Start menu: $lnk -> $($shortcut.TargetPath)"
    }
} finally {
    Pop-Location
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
}
