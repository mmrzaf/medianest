# Builds the Windows archive: dist\medianest-VERSION-windows-x86_64.zip
#
# The archive carries MediaNest, the GStreamer plugins it plays and reads
# videos with, and every DLL those need, found by following each file's
# imports. Needs the GStreamer MSVC development files (GSTREAMER_ROOT is
# their msvc_x86_64 folder), libheif from vcpkg as a static library
# (`libheif[core,libde265,dav1d]:x64-windows-static-md`, so no GPL encoder
# comes along), and the Visual Studio build tools.
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"').Matches[0].Groups[1].Value
$name = "medianest-$version-windows-x86_64"
$gstreamer = $env:GSTREAMER_ROOT
$sources = @((Join-Path $gstreamer 'bin'), (Join-Path $env:SystemRoot 'System32'))
# From System32 only the Visual C++ runtime comes along; the rest is Windows.
$fromSystem = @('vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll')

Write-Host "==> building MediaNest $version"
cargo build --release --locked -p medianest-app
if ($LASTEXITCODE -ne 0) { throw 'the build failed' }

$stage = 'dist\medianest'
$plugins = Join-Path $stage 'lib\gstreamer-1.0'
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

# Copies the DLLs a file imports, and theirs, next to the program.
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
            Copy-Item $candidate $stage
            Add-Imports $candidate
            break
        }
    }
}

Write-Host '==> collecting DLLs'
Add-Imports (Join-Path $stage 'medianest.exe')
Get-ChildItem $plugins -Filter *.dll | ForEach-Object { Add-Imports $_.FullName }

New-Item -ItemType Directory -Force (Join-Path $stage 'licenses') | Out-Null
Copy-Item LICENSE (Join-Path $stage 'LICENSE.txt')
Copy-Item data\fonts\OFL.txt (Join-Path $stage 'licenses\Inter-OFL.txt')
Copy-Item data\third-party.md (Join-Path $stage 'licenses\third-party.md')

Write-Host '==> packing'
Compress-Archive -Path $stage -DestinationPath "dist\$name.zip"
Write-Host "dist\$name.zip"
