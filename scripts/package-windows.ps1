# Builds the Windows archive: dist\medianest-VERSION-windows-x86_64.zip
#
# The archive carries MediaNest, the GStreamer plugins it plays and reads
# videos with, and every DLL those need, found by following each file's
# imports. The DLLs live in `lib`, a private assembly the program's manifest
# names, so the folder beside the program holds only it and its licences. Needs the GStreamer MSVC development files (GSTREAMER_ROOT is
# their msvc_x86_64 folder), libheif from vcpkg as a static library
# (`libheif[core,libde265,dav1d]:x64-windows-static-md`, so no GPL encoder
# comes along), the Visual Studio build tools, and cargo-about.
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"').Matches[0].Groups[1].Value
$name = "medianest-$version-windows-x86_64"
$gstreamer = $env:GSTREAMER_ROOT
$sources = @((Join-Path $gstreamer 'bin'), (Join-Path $env:SystemRoot 'System32'))
# From System32 only the Visual C++ runtime comes along; the rest is Windows.
$fromSystem = @('vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll')

Write-Host "==> building MediaNest $version"
cargo build --release --locked -p medianest-app --features lib-folder
if ($LASTEXITCODE -ne 0) { throw 'the build failed' }

$stage = 'dist\medianest'
$lib = Join-Path $stage 'lib'
$plugins = Join-Path $lib 'gstreamer-1.0'
Remove-Item -Recurse -Force $stage, "dist\$name.zip" -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $plugins | Out-Null
Copy-Item target\release\medianest.exe $stage

$required = @('coreelements', 'typefindfunctions', 'playback', 'app', 'audioconvert',
    'audioresample', 'volume', 'autodetect', 'wasapi', 'isomp4', 'matroska', 'avi',
    'mpegtsdemux', 'videofilter', 'audioparsers', 'videoparsersbad', 'libav',
    'videoconvertscale', 'dav1d', 'vpx', 'mulaw', 'alaw',
    'adpcmdec')
$optional = @('wasapi2', 'directsound', 'd3d11', 'd3d12', 'opus', 'vorbis', 'id3demux')
foreach ($plugin in $required) {
    Copy-Item (Join-Path $gstreamer "lib\gstreamer-1.0\gst$plugin.dll") $plugins
}
foreach ($plugin in $optional) {
    $file = Join-Path $gstreamer "lib\gstreamer-1.0\gst$plugin.dll"
    if (Test-Path $file) { Copy-Item $file $plugins }
}

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$dumpbin = & $vswhere -latest -products * -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe' |
    Select-Object -First 1
if (-not $dumpbin) { throw 'dumpbin was not found' }

# Copies the DLLs a file imports, and theirs, into lib.
$bundled = @{}
function Add-Imports([string] $file) {
    $imports = & $dumpbin /nologo /dependents $file |
        ForEach-Object { $_.Trim() } |
        Where-Object { $_ -match '\.dll$' }
    foreach ($import in $imports) {
        $key = $import.ToLowerInvariant()
        if ($bundled.ContainsKey($key)) { continue }
        foreach ($folder in $sources) {
            $candidate = Join-Path $folder $import
            if (-not (Test-Path $candidate)) { continue }
            if ($folder -like "$env:SystemRoot*" -and $fromSystem -notcontains $key) { break }
            $bundled[$key] = $true
            Copy-Item $candidate $lib
            Add-Imports $candidate
            break
        }
    }
}

Write-Host '==> collecting DLLs'
Add-Imports (Join-Path $stage 'medianest.exe')
Get-ChildItem $plugins -Filter *.dll | ForEach-Object { Add-Imports $_.FullName }
# The assembly's manifest; its identity is the one crates/medianest-app/build.rs
# puts in the program's manifest.
$files = Get-ChildItem $lib -Filter *.dll | ForEach-Object { "  <file name=`"$($_.Name)`"/>" }
@(
    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    '<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">'
    '  <assemblyIdentity type="win32" name="lib" version="1.0.0.0" processorArchitecture="amd64"/>'
    $files
    '</assembly>'
) | Set-Content -Encoding utf8 (Join-Path $lib 'lib.manifest')

Write-Host '==> collecting licences'
$licences = Join-Path $stage 'licenses'
New-Item -ItemType Directory -Force $licences | Out-Null
Copy-Item LICENSE (Join-Path $stage 'LICENSE.txt')
Copy-Item data\fonts\OFL.txt (Join-Path $licences 'Inter-OFL.txt')
Copy-Item data\third-party.md (Join-Path $licences 'third-party.md')
# The licence texts of the GStreamer build the DLLs come from, one folder
# per project; the development files carry them.
$gstreamerLicences = Join-Path $gstreamer 'share\licenses'
if (-not (Get-ChildItem $gstreamerLicences -Recurse -File -ErrorAction SilentlyContinue)) {
    throw "GStreamer's licence texts are not in '$gstreamerLicences'"
}
Copy-Item -Recurse $gstreamerLicences (Join-Path $licences 'gstreamer')
# The copyright of each library vcpkg built into the program.
$ports = Join-Path $env:VCPKG_ROOT "installed\$env:VCPKGRS_TRIPLET\share"
foreach ($port in 'libheif', 'libde265', 'dav1d') {
    Copy-Item (Join-Path $ports "$port\copyright") (Join-Path $licences "$port.txt")
}
# The Rust crates built into the program.
cargo about generate --locked --fail --manifest-path crates\medianest-app\Cargo.toml `
    --target x86_64-pc-windows-msvc -o (Join-Path $licences 'rust-crates.txt') about.hbs
if ($LASTEXITCODE -ne 0) { throw 'cargo-about failed' }

Write-Host '==> packing'
Compress-Archive -Path $stage -DestinationPath "dist\$name.zip"
Write-Host "dist\$name.zip"
