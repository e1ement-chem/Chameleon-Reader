#Requires -Version 5.1
<#
Run the installer twice in a temporary directory with separate shell folders
and a private registry key. No default application or user setting is changed.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$PortableDirectory,
    [string]$MakeNSISPath,
    [string]$WorkDirectory = [IO.Path]::GetTempPath(),
    [string]$Report
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (![Environment]::Is64BitProcess) { throw 'Run this check with 64-bit PowerShell' }
$source = (Get-Item -LiteralPath $PortableDirectory).FullName.TrimEnd('\')
$work = (Resolve-Path -LiteralPath $WorkDirectory).Path.TrimEnd('\')
$id = 'CR-Check-' + [guid]::NewGuid().ToString('N')
$test = Join-Path $work $id
$key = 'HKCU:\Software\' + $id
if ((Test-Path -LiteralPath $test) -or (Test-Path -LiteralPath $key)) { throw 'Expected a new test area' }
$null = New-Item -ItemType Directory -Path $test
$installed = Join-Path $test '安装 位置'
$program = Join-Path $installed '变色龙.exe'
$menu = Join-Path $test '开始菜单\变色龙阅读器.lnk'
$desktop = Join-Path $test '桌面\变色龙阅读器.lnk'
$uninstaller = Join-Path $installed 'Uninstall.exe'
$fixture = Join-Path $test '临时配置'
$null = New-Item -ItemType Directory -Path $fixture
$book = Join-Path $fixture '书架.txt'
$extra = Join-Path $installed '个人阅读文件.txt'
$portable = @(Get-ChildItem -LiteralPath $source -Recurse -File -Force)
$sha = @{}
foreach ($file in $portable) {
    $sha[$file.FullName.Substring($source.Length+1)] = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
}

function Invoke-InstallerProcess([string]$Path, [string]$Arguments) {
    if (![IO.Path]::GetFullPath($Path).StartsWith($test+'\',[StringComparison]::OrdinalIgnoreCase)) {
        throw 'Only run temporary check artifacts'
    }
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $Path
    $info.Arguments = $Arguments
    $info.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.WorkingDirectory = $test
    $info.EnvironmentVariables['APPDATA'] = $fixture
    $info.EnvironmentVariables['LOCALAPPDATA'] = $fixture
    $info.EnvironmentVariables['TEMP'] = $fixture
    $info.EnvironmentVariables['TMP'] = $fixture
    $child = [Diagnostics.Process]::Start($info)
    try {
        if (!$child.WaitForExit(360000)) { throw "Timed out running $Path" }
        return $child.ExitCode
    } finally { $child.Dispose() }
}

function Assert-Installation([bool]$ExpectDesktop) {
    $meta = Get-ItemProperty -LiteralPath $key
    if ($meta.InstallLocation -ne $installed -or $meta.DisplayVersion -ne '1.0.1' -or
        $meta.UninstallString -ne ('"'+$uninstaller+'"') -or $meta.DisplayName -ne '变色龙阅读器') {
        throw 'Incorrect uninstall registration'
    }
    foreach ($name in $sha.Keys) {
        $hash = (Get-FileHash -LiteralPath (Join-Path $installed $name) -Algorithm SHA256).Hash
        if ($sha[$name] -ne $hash) { throw "Mismatch after installation: $name" }
    }
    if ((Test-Path -LiteralPath $desktop) -ne $ExpectDesktop) { throw 'Incorrect desktop option' }
    if (!(Test-Path -LiteralPath $uninstaller)) { throw 'No uninstaller' }
    $shell = New-Object -ComObject WScript.Shell
    $shortcuts = @($menu)
    if ($ExpectDesktop) { $shortcuts += $desktop }
    foreach ($item in $shortcuts) {
        if (!(Test-Path -LiteralPath $item)) { throw "Missing shortcut: $item" }
        if ($shell.CreateShortcut($item).TargetPath -ne $program) { throw 'Shortcut target is incorrect' }
    }
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($shell)
    Write-Host "Verified $($sha.Count) installed files. Desktop shortcut: $ExpectDesktop"
}

try {
    $setup = & (Join-Path $PSScriptRoot 'installer.ps1') -PortableDirectory $source -OutputDirectory $test -MakeNSISPath $MakeNSISPath -CheckProfile $test
    if ($setup -ne (Join-Path $test 'Chameleon-Installer-Check.exe')) { throw 'Expected the isolation build' }
    [IO.File]::WriteAllText($book, '第八章')
    if ((Invoke-InstallerProcess $setup '/S') -ne 0) { throw 'Failed to install' }
    Assert-Installation $false
    $locked = [IO.File]::Open($program,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
    try {
        if ((Invoke-InstallerProcess $setup '/S') -eq 0) { throw 'Setup failed to detect a locked executable' }
    } finally { $locked.Dispose() }
    [IO.File]::WriteAllText($extra, '第九章')
    if ((Invoke-InstallerProcess $setup '/S /DESKTOP') -ne 0) { throw 'Failed to upgrade' }
    Assert-Installation $true
    $check = Join-Path $test '安装后自检.json'
    if ((Invoke-InstallerProcess $program ('--self-test "'+$check+'"')) -ne 0) { throw 'Installed program failed its self-test' }
    $status = Get-Content -LiteralPath $check -Raw -Encoding UTF8 | ConvertFrom-Json
    if (!$status.ok) { throw 'Installed app reported failure' }
    if ((Invoke-InstallerProcess $uninstaller '/S') -ne 0) { throw 'Uninstall failed' }
    $until = [DateTime]::UtcNow.AddSeconds(90)
    while ((Test-Path -LiteralPath $uninstaller) -and [DateTime]::UtcNow -lt $until) { Start-Sleep -Milliseconds 100 }
    foreach ($removed in @($key,$menu,$desktop,$uninstaller)) {
        if (Test-Path -LiteralPath $removed) { throw "Still present after uninstall: $removed" }
    }
    foreach ($name in $sha.Keys) {
        if (Test-Path -LiteralPath (Join-Path $installed $name)) { throw "Leftover file: $name" }
    }
    if ([IO.File]::ReadAllText($extra) -ne '第九章' -or [IO.File]::ReadAllText($book) -ne '第八章') {
        throw 'An unowned file was modified'
    }
    if ((Invoke-InstallerProcess $setup '/S') -eq 0) { throw 'Unexpected overwrite of nonempty folder' }
    if (Test-Path -LiteralPath $program) { throw 'Existing folder was not protected' }
    $summary = [ordered]@{
        ok=$true
        app_version=$status.version
        files_checked_twice=$sha.Count
        installation_build='Isolated test registry and shell folders'
        self_test=$true
        start_menu=$true
        optional_desktop=$true
        upgrade=$true
        locked_upgrade_rejected=$true
        uninstall=$true
        preserved_data=$true
        protected_existing_folder=$true
    } | ConvertTo-Json
} finally {
    if (Test-Path -LiteralPath $key) { Remove-Item -LiteralPath $key -ErrorAction Stop }
    # Windows can briefly keep the last installer image open after process exit.
    for ($attempt = 0; ; $attempt++) {
        $resolved = (Resolve-Path -LiteralPath $test).Path
        if ($id -notmatch '^CR-Check-[0-9a-f]{32}$' -or $resolved -ne $test -or
            [IO.Path]::GetFileName($resolved) -ne $id -or
            [IO.Path]::GetDirectoryName($resolved) -ne $work -or
            ((Get-Item -LiteralPath $resolved).Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            (Get-ChildItem -LiteralPath $resolved -Force -Recurse -Attributes ReparsePoint)) {
            throw 'Temporary directory could not be validated'
        }
        try {
            [IO.Directory]::Delete($resolved, $true)
            break
        } catch [IO.IOException] {
            # Retry only ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION.
            $code = $_.Exception.GetBaseException().HResult
            if ($code -notin 0x80070020, 0x80070021 -or $attempt -ge 40) { throw }
            Start-Sleep -Milliseconds 250
        }
    }
}
if ($Report) { [IO.File]::WriteAllText($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Report), $summary, [Text.UTF8Encoding]::new($false)) }
Write-Output $summary
