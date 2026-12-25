//! The text of the Windows launchers as `source-launcher.mjs` writes them, cut where a value
//! goes in. Taken from the original's own functions, not retyped.

/// The PowerShell the `.cmd` launchers run to fetch a portable Node.
pub const CMD_NODE_DOWNLOAD_POWERSHELL: &str = r###"$ErrorActionPreference='Stop'; [Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12; $ProgressPreference='SilentlyContinue'; $dir=$env:STRADA_NODE_TMP; $zip=$env:STRADA_NODE_ZIP; $base='https://nodejs.org/dist/'+$env:STRADA_NODE_VERSION+'/'; $zipPath=Join-Path $dir $zip; $sumsPath=Join-Path $dir 'SHASUMS256.txt'; Invoke-WebRequest -Uri ($base+$zip) -OutFile $zipPath -UseBasicParsing; Invoke-WebRequest -Uri ($base+'SHASUMS256.txt') -OutFile $sumsPath -UseBasicParsing; $expected=$null; foreach($line in Get-Content -LiteralPath $sumsPath){$fields=$line.Trim() -split '\s+'; if($fields.Count -eq 2 -and $fields[1] -eq $zip){$expected=$fields[0]}}; if(-not $expected){throw ('SHASUMS256.txt lists no '+$zip)}; $fs=[IO.File]::OpenRead($zipPath); try{$actual=[BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($fs)).Replace('-','')}finally{$fs.Dispose()}; if($actual -ne $expected){throw ('SHA-256 mismatch for '+$zip)}; [void][Reflection.Assembly]::LoadWithPartialName('System.IO.Compression.FileSystem'); [IO.Compression.ZipFile]::ExtractToDirectory($zipPath,$dir)"###;

pub(super) const CMD_HEAD: &str = r###"@echo off
setlocal
set "STRADA_SOURCE_LAUNCHER="###;

pub(super) const CMD_BEFORE_DOWNLOAD: &str = r###""
:: --- Node.js resolution with portable fallback ---
if defined STRADA_NODE_PATH ( set "NODE_EXE=%STRADA_NODE_PATH%" & goto :strada_found )
where node >nul 2>nul
if not errorlevel 1 ( set "NODE_EXE=node" & goto :strada_found )
if defined LOCALAPPDATA ( set "SNDIR=%LOCALAPPDATA%\Strada\node" ) else ( set "SNDIR=%USERPROFILE%\AppData\Local\Strada\node" )
if exist "%SNDIR%\node.exe" ( set "NODE_EXE=%SNDIR%\node.exe" & goto :strada_found )
echo. & echo Node.js is not installed. Strada can download a portable copy (~30 MB, one-time).
echo Install to: %SNDIR% & echo.
set /p "CONFIRM=Download portable Node.js now? [Y/n] "
if /i "%CONFIRM%"=="n" ( echo Install Node.js from https://nodejs.org or set STRADA_NODE_PATH & exit /b 1 )
if /i "%CONFIRM%"=="no" ( echo Install Node.js from https://nodejs.org or set STRADA_NODE_PATH & exit /b 1 )
set "ARCH=x64"
if "%PROCESSOR_ARCHITECTURE%"=="ARM64" set "ARCH=arm64"
if "%PROCESSOR_ARCHITEW6432%"=="ARM64" set "ARCH=arm64"
:: One set per line: cmd expands %NV% when it reads the line, so a set and a use
:: on the same line gave a zip name without the version.
set "NV=v22.18.0"
set "ZN=node-%NV%-win-%ARCH%.zip"
echo. & echo Downloading Node.js %NV% (%ARCH%)...
set "TD=%TEMP%\strada-node-install"
if exist "%TD%" rmdir /s /q "%TD%"
mkdir "%TD%" & mkdir "%SNDIR%" 2>nul
:: PowerShell reads the paths from the environment, not from %VAR% in its source,
:: and extracts only a zip that matches the release's SHASUMS256.txt (OPS-17).
set "STRADA_NODE_TMP=%TD%"
set "STRADA_NODE_ZIP=%ZN%"
set "STRADA_NODE_VERSION=%NV%"
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command ""###;

pub(super) const CMD_TAIL: &str = r###""
if errorlevel 1 ( echo Download or checksum verification failed. Install Node.js from https://nodejs.org & rmdir /s /q "%TD%" 2>nul & exit /b 1 )
set "EX=%TD%\node-%NV%-win-%ARCH%"
copy /y "%EX%\node.exe" "%SNDIR%\node.exe" >nul
for %%F in (npm npm.cmd npx npx.cmd corepack corepack.cmd) do ( if exist "%EX%\%%F" copy /y "%EX%\%%F" "%SNDIR%\%%F" >nul )
if exist "%EX%\node_modules" xcopy /e /i /q /y "%EX%\node_modules" "%SNDIR%\node_modules" >nul
rmdir /s /q "%TD%" 2>nul
echo Installed Node.js %NV% to %SNDIR% & echo.
set "NODE_EXE=%SNDIR%\node.exe"
:strada_found
if /i "%NODE_EXE%"=="node" goto :strada_path_ready
for %%I in ("%NODE_EXE%") do set "NDIR=%%~dpI"
set "NDIR=%NDIR:~0,-1%"
echo "%PATH%" | findstr /i /c:"%NDIR%" >nul 2>nul
if errorlevel 1 set "PATH=%NDIR%;%PATH%"
:strada_path_ready
set "STRADA_NODE_PATH=%NODE_EXE%"
"%NODE_EXE%" "%STRADA_SOURCE_LAUNCHER%" --wrapper-kind cmd --wrapper-path "%~f0" %*
exit /b %ERRORLEVEL%
"###;

pub(super) const POWERSHELL_HEAD: &str = r###"$ErrorActionPreference = "Stop"
# --- Node.js resolution with portable fallback ---
$nodePath = $null
if ($env:STRADA_NODE_PATH) { $nodePath = $env:STRADA_NODE_PATH }
if (-not $nodePath) { $nodePath = (Get-Command node -ErrorAction SilentlyContinue).Source }
if (-not $nodePath) {
  $stradaLocal = if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { Join-Path $env:USERPROFILE 'AppData\Local' }
  $portable = Join-Path $stradaLocal 'Strada\node\node.exe'
  if (Test-Path $portable) { $nodePath = $portable }
}
if (-not $nodePath) {
  $stradaLocal = if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { Join-Path $env:USERPROFILE 'AppData\Local' }
  $nodeDir = Join-Path $stradaLocal 'Strada\node'
  $nodeVer = 'v22.18.0'
  $arch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64' -or $env:PROCESSOR_ARCHITEW6432 -eq 'ARM64') { 'arm64' } else { 'x64' }
  Write-Host ''; Write-Host 'Node.js is not installed. Strada can download a portable copy (~30 MB, one-time).'
  Write-Host "Install to: $nodeDir"; Write-Host ''
  $r = Read-Host 'Download portable Node.js now? [Y/n]'
  if ($r -and $r.ToLower() -eq 'n') { Write-Host 'Install Node.js from https://nodejs.org or set STRADA_NODE_PATH'; exit 1 }
  $zip = "node-$nodeVer-win-$arch.zip"; $url = "https://nodejs.org/dist/$nodeVer/$zip"
  $tmp = Join-Path ([IO.Path]::GetTempPath()) 'strada-node-install'
  try {
    New-Item -ItemType Directory -Path $tmp -Force | Out-Null; New-Item -ItemType Directory -Path $nodeDir -Force | Out-Null
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $ProgressPreference = 'SilentlyContinue'; Write-Host "Downloading Node.js $nodeVer ($arch)..."
    Invoke-WebRequest -Uri $url -OutFile (Join-Path $tmp $zip) -UseBasicParsing
    # Extract only an archive listed in the official SHASUMS256.txt of this release (OPS-17).
    $sums = Join-Path $tmp 'SHASUMS256.txt'
    Invoke-WebRequest -Uri "https://nodejs.org/dist/$nodeVer/SHASUMS256.txt" -OutFile $sums -UseBasicParsing
    $expected = Get-Content -LiteralPath $sums | ForEach-Object { $f = $_.Trim() -split '\s+'; if ($f.Count -eq 2 -and $f[1] -eq $zip) { $f[0] } } | Select-Object -First 1
    if (-not $expected) { throw "SHASUMS256.txt lists no $zip" }
    # .NET rather than Get-FileHash, which is missing when PowerShell 5.1 inherits a PowerShell 7 PSModulePath.
    $fs = [IO.File]::OpenRead((Join-Path $tmp $zip)); try { $actual = [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($fs)).Replace('-', '') } finally { $fs.Dispose() }
    if ($actual -ne $expected) { throw "SHA-256 mismatch for $zip" }
    # .NET rather than Expand-Archive, for the same PSModulePath reason; it does not overwrite, so a killed install's folder goes first.
    $ex = Join-Path $tmp "node-$nodeVer-win-$arch"; if (Test-Path -LiteralPath $ex) { Remove-Item -LiteralPath $ex -Recurse -Force }
    [void][Reflection.Assembly]::LoadWithPartialName('System.IO.Compression.FileSystem'); [IO.Compression.ZipFile]::ExtractToDirectory((Join-Path $tmp $zip), $tmp)
    Copy-Item (Join-Path $ex 'node.exe') $nodeDir -Force
    foreach ($f in @('npm','npm.cmd','npx','npx.cmd','corepack','corepack.cmd')) { $s = Join-Path $ex $f; if (Test-Path $s) { Copy-Item $s $nodeDir -Force } }
    $nm = Join-Path $ex 'node_modules'; if (Test-Path $nm) { Copy-Item $nm (Join-Path $nodeDir 'node_modules') -Recurse -Force }
    Write-Host "Installed Node.js $nodeVer to $nodeDir"
    $nodePath = Join-Path $nodeDir 'node.exe'
  } catch { Write-Host "Download failed: $_"; Write-Host 'Install Node.js from https://nodejs.org'; exit 1 }
  finally { if (Test-Path $tmp) { Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}
$env:STRADA_NODE_PATH = $nodePath
$nd = Split-Path -Parent $nodePath; if ($env:PATH -notlike "*$nd*") { $env:PATH = "$nd;$env:PATH" }
$launcherPath = $MyInvocation.MyCommand.Path
& $nodePath "###;

pub(super) const POWERSHELL_TAIL: &str = r###" '--wrapper-kind' 'powershell' '--wrapper-path' $launcherPath @args
exit $LASTEXITCODE
"###;
