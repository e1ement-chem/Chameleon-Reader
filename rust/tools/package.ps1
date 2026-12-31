#Requires -Version 5.1
<#
Run from any directory after building the release executable and the Rust HTML report.
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\rust\tools\package.ps1
  -StageOnly copies and validates the package tree in work\packtest without publishing.
No previous distribution is removed or replaced.
#>
[CmdletBinding()]
param([switch]$StageOnly, [switch]$TrialArchive, [string]$OutputRoot)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$Project = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$Root = Split-Path -Parent $Project
$Utf8 = [Text.UTF8Encoding]::new($false)
$Utf8Bom = [Text.UTF8Encoding]::new($true)
$FolderName = 'Chameleon-1.0'
$ArchiveName = 'Chameleon-1.0-Windows-x64.zip'
$ChecksumName = [IO.Path]::ChangeExtension($ArchiveName, '.sha256')
$PublishedNames = @($FolderName, $ArchiveName, $ChecksumName)
$BuildRoot = if ($OutputRoot) { [IO.Path]::GetFullPath($OutputRoot) } else { $Root }
$Dist = Join-Path $BuildRoot 'dist' 
$Models = Join-Path $Root 'anytext\models69'
$Runtime = Join-Path $Project 'runtime'
$Binary = Join-Path $Project 'target\release\chameleon.exe'
$FallbackFont = Join-Path $Project 'assets\NotoSansSC.ttf'
$Handbook = Join-Path $Project 'reports\guide.html'
$FontPack = Join-Path $Project 'assets\fonts'
$Python = Join-Path $Root '.venv\Scripts\python.exe'
if (!(Test-Path -LiteralPath $Python -PathType Leaf)) { $Python = (Get-Command python.exe).Source }
$Skia = Join-Path $Runtime 'libSkiaSharp.dll'

function Assert-PlainDirectory([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) {
        [void][IO.Directory]::CreateDirectory($Path)
    }
    $item = Get-Item -LiteralPath $Path -Force
    if (!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Expected a regular directory at $Path"
    }
}

function Assert-ReleaseTargets {
    if (Test-Path -LiteralPath $Dist) {
        Assert-PlainDirectory $Dist
        foreach ($name in $PublishedNames) {
            $destination = Join-Path $Dist $name
            if (Test-Path -LiteralPath $destination) {
                throw "Existing release left intact at $destination. Relocate it before publishing again."
            }
        }
    }
}

function Get-WindowsPackages {
    # Cargo resolves the locked Windows dependency graph, including build-time crates.
    $oldEncoding = [Console]::OutputEncoding
    try {
        [Console]::OutputEncoding = $Utf8
        $json = & cargo metadata --offline --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc --manifest-path (Join-Path $Project 'Cargo.toml')
        if ($LASTEXITCODE -ne 0) {
            throw 'Cargo metadata failed. First build the locked release for x86_64-pc-windows-msvc.'
        }
        $metadata = ($json -join [Environment]::NewLine) | ConvertFrom-Json
    } finally {
        [Console]::OutputEncoding = $oldEncoding
    }
    $metadata.packages | Where-Object { $_.id -ne $metadata.resolve.root } | Sort-Object name,version
}

function Write-CargoNotices([string]$Destination) {
    $packages = @(Get-WindowsPackages)
    if ($packages.Count -eq 0) {throw 'The Windows dependency list is empty.'}
    # Some crates in shared upstream workspaces carry only the SPDX declaration.
    # Reuse the matching, unmodified standard license from another locked crate.
    $apache = $packages | Where-Object name -eq 'anyhow' | Select-Object -First 1
    $boost = $packages | Where-Object name -eq 'error-code' | Select-Object -First 1
    $apacheFile = Get-Item -LiteralPath (Join-Path (Split-Path -Parent $apache.manifest_path) 'LICENSE-APACHE')
    $boostFile = Get-Item -LiteralPath (Join-Path (Split-Path -Parent $boost.manifest_path) 'LICENSE')
    $index = [Text.StringBuilder]::new()
    $bodies = [Text.StringBuilder]::new()
    $keys = @{}
    [void]$index.AppendLine('Chameleon 1.0 for Windows x64')
    [void]$index.AppendLine('Third-party Rust packages, including build dependencies')
    [void]$index.AppendLine('Matching license texts are collected below and shared by reference.')
    [void]$index.AppendLine('Runtime and model notices are bundled separately under notices and models.')
    foreach ($package in $packages) {
        $dir = Split-Path -Parent $package.manifest_path
        $files = @(Get-ChildItem -LiteralPath $dir -File -Recurse -Force | Where-Object {
            $_.Name -match '(?i)(licen[cs]e|copyright|notice|copying|^OFL\.txt$|^UFL\.txt$|^Hack-Regular\.txt$)' -and
            $_.Extension -notin '.rs','.png','.ttf','.woff'
        } | Sort-Object FullName)
        if ($package.license_file) {
            $explicit = Join-Path $dir $package.license_file
            if (!$files.Count -or $explicit -notin $files.FullName) { $files += Get-Item -LiteralPath $explicit }
        }
        if (!$files.Count -or $package.name -eq 'epaint_default_fonts') {
            if ($package.license -match 'Apache-2\.0') { $files += $apacheFile }
            elseif ($package.license -eq 'BSL-1.0') { $files += $boostFile }
            else { throw "No license notice found for $($package.name) $($package.version)" }
        }
        [void]$index.AppendLine()
        [void]$index.AppendLine("$($package.name) $($package.version)    $($package.license)")
        if ($package.authors) { [void]$index.AppendLine($package.authors -join ', ') }
        if ($package.repository) { [void]$index.AppendLine($package.repository) }
        [void]$index.AppendLine("https://crates.io/crates/$($package.name)/$($package.version)")
        foreach ($file in $files) {
            $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
            if (!$keys.ContainsKey($hash)) {
                $id = 'T{0:000}' -f ($keys.Count + 1)
                $keys[$hash] = $id
                [void]$bodies.AppendLine()
                [void]$bodies.AppendLine("===== $id =====")
                [void]$bodies.AppendLine([IO.File]::ReadAllText($file.FullName, $Utf8))
            }
            [void]$index.AppendLine("  $($file.Name)    $($keys[$hash])")
        }
    }
    [void]$index.AppendLine()
    [void]$index.AppendLine('License and notice texts')
    [void]$index.Append($bodies.ToString())
    [IO.File]::WriteAllText($Destination, $index.ToString(), $Utf8Bom)
    Write-Host "Bundled $($packages.Count) Rust packages with $($keys.Count) distinct license and notice texts."
}

function Test-ModelCopies([string]$Path) {
    $sources = [IO.File]::ReadAllText((Join-Path $Path 'SOURCES.txt'), $Utf8)
    # The upstream hashes are provenance. Check copies against the separate
    # list of derived files in the same document and the pinned model pack.
    $entries = [regex]::Matches($sources, '(?im)^([A-Za-z0-9_.-]+\.onnx)  SHA256 ([0-9a-f]{64})\r?$')
    if ($entries.Count -ne 3) {throw 'Expected three model checksums in SOURCES.txt.'}
    $expected = @('PP-OCRv6_det_medium.onnx','PP-OCRv6_rec_medium.onnx','ch_PP-OCRv5_rec_server.onnx')
    $actual = @($entries | ForEach-Object { $_.Groups[1].Value })
    if (Compare-Object -ReferenceObject $expected -DifferenceObject $actual) { throw "Unexpected derived model names" }
    foreach ($entry in $entries) {
        $file = Join-Path $Path $entry.Groups[1].Value
        if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $entry.Groups[2].Value) {
            throw "Model checksum mismatch: $file"
        }
    }
}

function New-VerifiedArchive([string]$Source, [string]$Zip) {
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $files = @(Get-ChildItem -LiteralPath $Source -Recurse -File | Sort-Object FullName)
    $expected = @{}
    $archive = [IO.Compression.ZipFile]::Open($Zip, [IO.Compression.ZipArchiveMode]::Create, [Text.Encoding]::UTF8)
    try {
        foreach ($file in $files) {
            $relative = $file.FullName.Substring($Source.Length+1).Replace('\','/')
            $name = "$FolderName/$relative"
            $expected[$name] = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $archive, $file.FullName, $name, [IO.Compression.CompressionLevel]::Optimal)
        }
    } finally {
        $archive.Dispose()
    }
    # Verify every decompressed byte stream, not only timestamps and sizes.
    $archive = [IO.Compression.ZipFile]::OpenRead($Zip)
    try {
        foreach ($entry in $archive.Entries) {
            $stream = $entry.Open()
            try { $digest = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash }
            finally { $stream.Dispose() }
            if ($expected[$entry.FullName] -ne $digest) {throw "Failed archive check for $($entry.FullName)"}
            $expected.Remove($entry.FullName)
        }
        if ($expected.Count -ne 0) {throw 'Archive is missing one or more release files.'}
    } finally {
        $archive.Dispose()
    }
}

function Test-IsolatedPackage([string]$Folder, [string]$Output) {
    # The package is outside target/, and this child cannot find developer
    # runtimes via PATH. --self-test does not show a GUI or register hotkeys.
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = Join-Path $Folder '变色龙.exe'
    $start.Arguments = '--self-test "' + $Output + '"'
    $start.WorkingDirectory = Split-Path -Parent $Output
    $start.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.EnvironmentVariables['LOCALAPPDATA'] = (Join-Path (Split-Path -Parent $Output) 'qa-profile')
    $start.EnvironmentVariables['PATH'] = Join-Path $env:SystemRoot 'System32'
    $process = [Diagnostics.Process]::Start($start)
    try {
        if (!$process.WaitForExit(120000)) { throw 'Chameleon self-test timed out.' }
        if (!(Test-Path -LiteralPath $Output -PathType Leaf)) {
            throw "Self-test failed before producing a report, exit code $($process.ExitCode)"
        }
        $content = [IO.File]::ReadAllText($Output, $Utf8)
        $result = $content | ConvertFrom-Json
        if (($process.ExitCode -ne 0) -or !$result.ok -or ($result.detected_lines -ne 5) -or ($result.version -ne '1.0.1') -or ($result.additional_checks.Count -ne 2) -or ($result.classics.Count -ne 1) -or ($result.classics[0].chapters -ne 100) -or (!$result.epub_text) -or ($result.auto_exact -lt 0.99) -or ($result.default_selected -ne 5)) {
            throw "Chameleon self-test failed: $content"
        }
        Write-Host "PASS: $($result.detected_lines) rows, redraw $($result.redraw.rgb_exact), replacement $($result.replacement.rgb_exact)."
    } finally {
        $process.Dispose()
    }
}

if (!$StageOnly -and !$TrialArchive) { Assert-ReleaseTargets }
if ((Get-FileHash -LiteralPath $FallbackFont -Algorithm SHA256).Hash -ne 'A3041811A78C361B1DE50F953C805E0244951C21C5BD412F7232EF0D899AF0DA') {
    throw 'Unexpected Noto Sans SC file'
}
if ((Get-FileHash -LiteralPath $Skia -Algorithm SHA256).Hash -ne '9F01058A37F223FD03CE5E25CDF7A7D986EA5421CC6F291DC27520E646138A44') {
    throw 'Unexpected libSkiaSharp.dll, expected the Windows x64 build of 4.159.0.'
}
foreach ($file in @((Join-Path $Runtime 'NotoSansSC-LICENSE.txt'), (Join-Path $Runtime 'cmudict-NOTICE.txt'), (Join-Path $Runtime 'jieba-NOTICE.txt'), $Binary, $Handbook, (Join-Path $Runtime 'FontPack-NOTICE.txt'), (Join-Path $Runtime 'SkiaSharp-NOTICE.txt'),
                  (Join-Path $Runtime 'SkiaSharp-LICENSE.txt'), (Join-Path $Runtime 'SkiaSharp-THIRD-PARTY-NOTICES.txt'),
                  (Join-Path $Runtime 'onnxruntime.dll'),
                  (Join-Path $Runtime 'onnxruntime_providers_shared.dll'),
                  (Join-Path $Runtime 'onnxruntime-LICENSE'), (Join-Path $Runtime 'onnxruntime-ThirdPartyNotices.txt'))) {
    if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing packaging input: $file" }
}

$work = Join-Path $BuildRoot 'work'
$stages = Join-Path $work 'packtest'
Assert-PlainDirectory $work
Assert-PlainDirectory $stages
$Stage = Join-Path $stages ('Rust ' + [guid]::NewGuid().ToString('N'))
Assert-PlainDirectory $Stage
$Package = Join-Path $Stage $FolderName
$Notices = Join-Path $Package 'notices'
$StagedModels = Join-Path $Package 'models'
Assert-PlainDirectory $Package
Assert-PlainDirectory $Notices
Assert-PlainDirectory $StagedModels
$FontDir = Join-Path $Package 'fonts'
Assert-PlainDirectory $FontDir
Copy-Item -LiteralPath $FallbackFont -Destination $FontDir
foreach ($item in Get-ChildItem -LiteralPath $FontPack -Force) {
    Copy-Item -LiteralPath $item.FullName -Destination $FontDir -Recurse
}
Write-Host "Staging in $Stage"
Copy-Item -LiteralPath (Join-Path $Root 'LICENSE') -Destination (Join-Path $Package 'LICENSE')
Copy-Item -LiteralPath $Binary -Destination (Join-Path $Package '变色龙.exe')
Copy-Item -LiteralPath $Handbook -Destination (Join-Path $Package '使用文档.html')
Copy-Item -LiteralPath (Join-Path $Project 'assets\Catalog-NOTICE.txt') -Destination $Notices
# Only verified worker files enter the portable bundle. Never copy a cache,
# locally downloaded book or test workspace into the release.
$manifest = [IO.File]::ReadAllLines((Join-Path $Project 'assets\sonovel.sha256'),$Utf8)
foreach ($row in $manifest) {
    if ($row -notmatch '^([a-f0-9]{64})  (.+)$') {throw 'Invalid So Novel component record'}
    $expected = $Matches[1]
    $relative = $Matches[2]
    if ($relative -in 'bridge/check.py','bridge/fixture.py') {continue}
    if ($relative -match '(^/|\\|:|(^|/)\.\.?(/|$))') {throw 'Invalid So Novel component name'}
    $part = Join-Path 'SoNovel' $relative
    $from = Join-Path $Project $part
    if ((Get-FileHash -LiteralPath $from -Algorithm SHA256).Hash -ne $expected) {throw "So Novel file mismatch: $relative"}
    $to = Join-Path $Package $part
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($to))
    [IO.File]::Copy($from,$to)
}
$versions = [Text.StringBuilder]::new()
foreach ($file in Get-ChildItem -LiteralPath $Runtime -File) {
    if ($file.Name -in 'libSkiaSharp.dll','onnxruntime.dll','onnxruntime_providers_shared.dll') {
        Copy-Item -LiteralPath $file.FullName -Destination $Package
        [void]$versions.AppendLine("$($file.Name)    $($file.VersionInfo.ProductVersion)    $($file.VersionInfo.LegalCopyright)")
    } elseif ($file.Name -match '(?i)licen[cs]e|copyright|notice|copying') {
        Copy-Item -LiteralPath $file.FullName -Destination $Notices
    }
}
[IO.File]::WriteAllText((Join-Path $Notices 'Runtime-components.txt'), $versions.ToString(), $Utf8Bom)
$toolchain = & rustc --print sysroot
if ($LASTEXITCODE -ne 0) { throw 'Unable to inspect the Rust toolchain.' }
$stdNotice = Join-Path $toolchain 'share\doc\rust\COPYRIGHT-library.html'
if (Test-Path -LiteralPath $stdNotice -PathType Leaf) {
    Copy-Item -LiteralPath $stdNotice -Destination (Join-Path $Notices 'Rust-standard-library.html')
}
foreach ($file in Get-ChildItem -LiteralPath $Models -File) {
    if ($file.Extension -in '.onnx','.txt','.md') {
        Copy-Item -LiteralPath $file.FullName -Destination $StagedModels
    }
}
Test-ModelCopies $StagedModels
& $Python -B -X utf8 (Join-Path $Project 'tools\model_pack.py') --check
if ($LASTEXITCODE -ne 0) { throw 'Unexpected optimized OCR weights.' }
Write-CargoNotices (Join-Path $Notices 'Cargo-licenses.txt')
& $Python -B -X utf8 (Join-Path $Project 'tools\fonts_pack.py') --check --package $Package
if ($LASTEXITCODE -ne 0) { throw 'Font pack validation failed' }
if ($StageOnly) {
    Test-IsolatedPackage $Package (Join-Path $Stage 'selftest.json')
    Write-Host "Staging only. No distribution changed. $Package"
    return
}

$zip = Join-Path $Stage $ArchiveName
New-VerifiedArchive $Package $zip
$hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
[IO.File]::WriteAllText((Join-Path $Stage $ChecksumName), "$hash  $ArchiveName" + [Environment]::NewLine, [Text.Encoding]::ASCII)
$selfTest = Join-Path $Stage 'portable-selftest.json'
Test-IsolatedPackage $Package $selfTest
if ($TrialArchive) {
    Write-Host "Trial archive. No distribution changed. $Stage"
    return
}
Copy-Item -LiteralPath $selfTest -Destination (Join-Path $Project 'reports\portable-selftest.json')

# Publish only the three named files/directories from this invocation. No
# wildcard replacement and no recursive deletion of a previous release.
Assert-PlainDirectory $Dist
Assert-ReleaseTargets
foreach ($name in $PublishedNames) {
    $source = (Resolve-Path -LiteralPath (Join-Path $Stage $name)).Path
    $dest = [IO.Path]::GetFullPath((Join-Path $Dist $name))
    if ((Split-Path -Parent $source) -ne $Stage -or (Split-Path -Parent $dest) -ne $Dist) {
        throw 'Refused a path outside the designated package directories.'
    }
    # DirectWrite can hold the embedded fallback open briefly after
    # the smoke test. Publish a byte-verified copy of the package tree.
    if ($name -eq $FolderName) {
        Copy-Item -LiteralPath $source -Destination $dest -Recurse
        foreach ($entry in Get-ChildItem -LiteralPath $source -Recurse -File) {
            $relative = $entry.FullName.Substring($source.Length + 1)
            $published = Join-Path $dest $relative
            if ((Get-FileHash -LiteralPath $entry.FullName).Hash -ne (Get-FileHash -LiteralPath $published).Hash) {
                throw "Published copy mismatch $relative"
            }
        }
    } else {
        Copy-Item -LiteralPath $source -Destination $dest
    }
}
Write-Host "Published $Dist\$ArchiveName"
Write-Host "SHA256  $hash"
