#Requires -Version 5.1
<#
Run with Windows PowerShell and the Unicode NSIS 3.13 compiler.
Example:
  .\installer.ps1 -PortableDirectory 'C:\build\Chameleon-1.0' -OutputDirectory 'C:\build\release'
Set -MakeNSISPath to the full path of makensis.exe when not on PATH.
-CheckProfile is reserved for installer_check.ps1. It produces a distinct test installer.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$PortableDirectory,
    [Parameter(Mandatory=$true)][string]$OutputDirectory,
    [string]$MakeNSISPath,
    [string]$CheckProfile
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$cargo = Get-Content -LiteralPath (Join-Path $PSScriptRoot '..\Cargo.toml') -Raw -Encoding UTF8
if ($cargo -notmatch '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"') { throw 'Expected a numeric package version' }
$Version = $Matches[1]
if (!$MakeNSISPath) {
    $installed = Get-Command makensis.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($installed) { $MakeNSISPath = $installed.Source }
    else { $MakeNSISPath = Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe' }
}
if (!(Test-Path -LiteralPath $MakeNSISPath -PathType Leaf)) { throw 'NSIS 3.13 not found. Supply -MakeNSISPath.' }
$compiler = (Resolve-Path -LiteralPath $MakeNSISPath).Path
$versionLine = & $compiler /VERSION
if ($LASTEXITCODE -ne 0 -or $versionLine -notmatch '^v3\.13\b') { throw "Expected NSIS 3.13, got $versionLine" }

$src = Get-Item -LiteralPath $PortableDirectory
if (!$src.PSIsContainer -or ($src.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw 'Use a regular directory for the portable build'
}
$source = $src.FullName.TrimEnd('\')
foreach ($name in '变色龙.exe','使用文档.html','onnxruntime.dll','libSkiaSharp.dll','SoNovel\app.jar','SoNovel\runtime\bin\java.exe','fonts\NotoSansSC.ttf') {
    if (!(Test-Path -LiteralPath (Join-Path $source $name) -PathType Leaf)) { throw "Missing $name" }
}
$destination = [IO.Directory]::CreateDirectory($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)).FullName
if (($destination+'\').StartsWith($source+'\',[StringComparison]::OrdinalIgnoreCase)) {
    throw 'Do not place the installer inside the portable folder'
}
$filename = "Chameleon-Reader-$Version-Windows-x64-Setup.exe"
$options = @('/V2','/WX','/INPUTCHARSET','UTF8',"/DAPP_VERSION=$Version")
if ($CheckProfile) {
    $testHome = (Get-Item -LiteralPath $CheckProfile).FullName
    $key = [IO.Path]::GetFileName($testHome)
    if ($key -notmatch '^CR-Check-[a-f0-9]{32}$') { throw 'Expected a new private test profile' }
    $options += @("/DCHECK_HOME=$testHome","/DCHECK_ID=$key")
    $filename = 'Chameleon-Installer-Check.exe'
}
$release = Join-Path $destination $filename
if (Test-Path -LiteralPath $release) { throw "Existing release preserved: $release" }
$icon = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '..\chameleon.ico')).FullName
$script = (Get-Item -LiteralPath (Join-Path $PSScriptRoot 'installer.nsi')).FullName
$stage = Join-Path $destination ('nsis-' + [guid]::NewGuid().ToString('N'))
$setup = Join-Path $stage 'ChameleonReader.exe'
$manifest = Join-Path $stage 'payload.nsh'
$art = Join-Path $stage 'reader.bmp'
$licensePage = Join-Path $stage 'license-page.txt'
$brand = Join-Path $PSScriptRoot '..\chameleon.png'
$license = Join-Path $source 'LICENSE'
if (!(Test-Path -LiteralPath $license -PathType Leaf)) { throw 'Missing release LICENSE' }

function New-ReaderArtwork {
    Add-Type -AssemblyName System.Drawing
    $image = [Drawing.Image]::FromFile($brand)
    $tile = [Drawing.Bitmap]::new(328,628,[Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $canvas = [Drawing.Graphics]::FromImage($tile)
    try {
        $canvas.Clear([Drawing.Color]::FromArgb(244,247,251))
        $canvas.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $canvas.PixelOffsetMode = [Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $canvas.DrawImage($image,56,200,216,216)
        $tile.Save($art,[Drawing.Imaging.ImageFormat]::Bmp)
    } finally {
        $canvas.Dispose()
        $tile.Dispose()
        $image.Dispose()
    }
}
$utf8 = [Text.UTF8Encoding]::new($true)

# Generate two matching literal lists. No recursive deletion or wildcard uninstall.
$rows = [Text.StringBuilder]::new()
$remove = [Text.StringBuilder]::new()
[void]$rows.AppendLine('!macro InstallFiles')
[void]$remove.AppendLine('!macro RemoveFiles')
$entries = @(Get-ChildItem -LiteralPath $source -Recurse -Force)
if ($entries | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint }) { throw 'Unexpected reparse point' }
$files = @($entries | Where-Object { !$_.PSIsContainer } | Sort-Object FullName)
$size = 0L
$last = $null
foreach ($file in $files) {
    $relative = $file.FullName.Substring($source.Length)
    if ($relative -match '(?i)^\\uninstall\.exe$|[\r\n]|\$\{|\\(profile|progress|pending)\.json$|\.(part|pdb|log|tmp)$') {
        throw "Unexpected payload name $relative"
    }
    $size += $file.Length
    $folder = $file.DirectoryName.Substring($source.Length).Replace('$','$$')
    if ($folder -ne $last) {
        [void]$rows.AppendLine('SetOutPath "$INSTDIR' + $folder + '"')
        $last = $folder
    }
    [void]$rows.AppendLine('File "' + $file.FullName + '"')
    [void]$remove.AppendLine('Delete "$INSTDIR' + $relative.Replace('$','$$') + '"')
}
foreach ($sub in ($entries | Where-Object PSIsContainer | Sort-Object { $_.FullName.Length } -Descending)) {
    $relative = $sub.FullName.Substring($source.Length)
    [void]$remove.AppendLine('RMDir "$INSTDIR' + $relative.Replace('$','$$') + '"')
}
[void]$rows.AppendLine('!macroend')
[void]$remove.AppendLine('!macroend')
$options += @("/DART=$art","/DLICENSE_PATH=$licensePage","/DAPP_ICON=$icon","/DOUT_FILE=$setup","/DPAYLOAD_LIST=$manifest",
              "/DESTIMATED_KB=$([Math]::Ceiling($size / 1KB))",$script)
[void][IO.Directory]::CreateDirectory($stage)
try {
    New-ReaderArtwork
    # NSIS LicenseData uses the system ANSI code page for BOM-less files.
    # The original UTF-8 license in the installed payload is kept byte-for-byte.
    [IO.File]::WriteAllText($licensePage, [IO.File]::ReadAllText($license), [Text.Encoding]::Unicode)
    [IO.File]::WriteAllText($manifest, $rows.ToString() + $remove.ToString(), $utf8)
    & $compiler @options
    if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $setup -PathType Leaf)) { throw "NSIS build failed ($LASTEXITCODE)" }
    Move-Item -LiteralPath $setup -Destination $release
} finally {
    foreach ($item in @($manifest,$setup,$art,$licensePage)) {
        if (Test-Path -LiteralPath $item -PathType Leaf) { Remove-Item -LiteralPath $item }
    }
    if ([IO.Directory]::GetFileSystemEntries($stage).Length -eq 0) { [IO.Directory]::Delete($stage) }
}
$hash = (Get-FileHash -LiteralPath $release -Algorithm SHA256).Hash.ToLowerInvariant()
Write-Host "$($files.Count) files. SHA256 $hash"
Write-Output $release
