<#
.SYNOPSIS
    Idempotent zero-experience build, deploy, package, diagnostics, and uninstall script for SLAP v3.0.
.EXAMPLE
    .\slap-manage.ps1 -Action install
    .\slap-manage.ps1 -Action package
    .\slap-manage.ps1 -Action doctor
    .\slap-manage.ps1 -Action uninstall
#>
[CmdletBinding()]
param(
    [ValidateSet('menu', 'build', 'deploy', 'install', 'update', 'package', 'status', 'doctor', 'uninstall')]
    [string]$Action = 'menu',
    [switch]$WithOBS,
    [switch]$PurgeData,
    [switch]$NoShortcuts
)

$ErrorActionPreference = 'Stop'
$RootDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$InstallDir = Join-Path $env:LOCALAPPDATA "Programs\SLAP"
$InstalledExe = Join-Path $InstallDir "slap.exe"
$DataDir = Join-Path $env:LOCALAPPDATA "slap"
$ObsExe = Join-Path $env:LOCALAPPDATA "Programs\OBS-Studio\bin\64bit\obs64.exe"
$ObsScenesDir = Join-Path $env:APPDATA "obs-studio\basic\scenes"
$Version = "3.0.0"

function Refresh-SessionPath {
    $cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
    if ((Test-Path $cargoBin) -and ($env:Path -split ';' -notcontains $cargoBin)) {
        $env:Path = "$cargoBin;$env:Path"
    }
    $machinePath = [Environment]::GetEnvironmentVariable("Path", "Machine")
    $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
    foreach ($seg in (($machinePath + ";" + $userPath) -split ';')) {
        if ($seg -and ($env:Path -split ';' -notcontains $seg)) {
            $env:Path = "$env:Path;$seg"
        }
    }
}

function Add-UserPathEntry([string]$Entry) {
    $current = [Environment]::GetEnvironmentVariable("Path", "User")
    $parts = @()
    if ($current) {
        $parts = $current -split ';' | Where-Object { $_ -and $_.Trim() -ne '' }
    }
    if ($parts -notcontains $Entry) {
        $next = ($parts + $Entry) -join ';'
        [Environment]::SetEnvironmentVariable("Path", $next, "User")
        Refresh-SessionPath
        Write-Host "Added to user PATH: $Entry"
    }
}

function Remove-UserPathEntry([string]$Entry) {
    $current = [Environment]::GetEnvironmentVariable("Path", "User")
    if (-not $current) { return }
    $norm = $Entry.TrimEnd('\').ToLowerInvariant()
    $filtered = ($current -split ';') | Where-Object {
        $_ -and ($_.Trim().TrimEnd('\').ToLowerInvariant() -ne $norm)
    }
    [Environment]::SetEnvironmentVariable("Path", ($filtered -join ';'), "User")
}

function Ensure-Toolchain {
    Refresh-SessionPath
    if (Get-Command cargo -ErrorAction SilentlyContinue) {
        return
    }
    Write-Host "Rust toolchain not found. Installing rustup automatically..."
    if (Get-Command winget -ErrorAction SilentlyContinue) {
        winget install --id Rustlang.Rustup --exact --silent --accept-package-agreements --accept-source-agreements
        Refresh-SessionPath
    }
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        $tmp = Join-Path $env:TEMP "rustup-init.exe"
        Write-Host "Downloading rustup-init.exe..."
        Invoke-WebRequest -Uri "https://win.rustup.rs/x86_64" -OutFile $tmp -UseBasicParsing
        & $tmp -y --profile default
        if ($LASTEXITCODE -ne 0) { throw "rustup-init failed with exit code $LASTEXITCODE" }
        Remove-Item -Force -ErrorAction SilentlyContinue $tmp
        Refresh-SessionPath
    }
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw "Failed to install Rust toolchain. Install manually from https://rustup.rs and retry."
    }
    Write-Host ("Rust ready: " + (& rustc --version))
}

function Stop-RunningSlap {
    $procs = Get-Process -Name "slap" -ErrorAction SilentlyContinue
    if ($procs) {
        Write-Host "Stopping running slap.exe instance(s)..."
        $procs | Stop-Process -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 400
    }
}

function Invoke-Build {
    Push-Location $RootDir
    try {
        Ensure-Toolchain
        Write-Host "Running cargo test..."
        & cargo test
        if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }
        Write-Host "Building optimized release executable..."
        & cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
        Write-Host "Built: $(Join-Path $RootDir 'target\release\slap.exe')"
    } finally {
        Pop-Location
    }
}

function Ensure-PortableOBS {
    if ((Test-Path $ObsExe) -or (Test-Path "C:\Program Files\obs-studio\bin\64bit\obs64.exe")) {
        Write-Host "OBS Studio already installed."
        return
    }
    Write-Host "Downloading portable OBS Studio 33.0.3 (user-local, no admin prompt)..."
    $dest = Join-Path $env:LOCALAPPDATA "Programs\OBS-Studio"
    New-Item -ItemType Directory -Force -Path $dest | Out-Null
    $zipTmp = Join-Path $env:TEMP "obs-studio-33.0.3.zip"
    Invoke-WebRequest -Uri "https://github.com/obsproject/obs-studio/releases/download/33.0.3/OBS-Studio-33.0.3-Windows-x64.zip" -OutFile $zipTmp -UseBasicParsing
    Expand-Archive -Path $zipTmp -DestinationPath $dest -Force
    Remove-Item -Force -ErrorAction SilentlyContinue $zipTmp
    Write-Host "OBS Studio extracted to $dest"
}

function New-Shortcut([string]$ShortcutPath, [string]$TargetPath, [string]$WorkingDir, [string]$Arguments, [string]$Description) {
    $ws = New-Object -ComObject WScript.Shell
    $sc = $ws.CreateShortcut($ShortcutPath)
    $sc.TargetPath = $TargetPath
    $sc.WorkingDirectory = $WorkingDir
    $sc.Arguments = $Arguments
    $sc.Description = $Description
    $sc.IconLocation = "$TargetPath,0"
    $sc.Save()
}

function Invoke-Deploy {
    Push-Location $RootDir
    try {
        $srcExe = Join-Path $RootDir "target\release\slap.exe"
        $altExe = Join-Path $RootDir "slap.exe"
        $sourceBinary = $null

        if (Test-Path (Join-Path $RootDir "Cargo.toml")) {
            $needsBuild = -not (Test-Path $srcExe)
            if (-not $needsBuild) {
                $exeTime = (Get-Item $srcExe).LastWriteTimeUtc
                $newer = Get-ChildItem -Path (Join-Path $RootDir "src"), (Join-Path $RootDir "web"), (Join-Path $RootDir "config") -Recurse -File -ErrorAction SilentlyContinue |
                    Where-Object { $_.LastWriteTimeUtc -gt $exeTime } | Select-Object -First 1
                if ($newer) { $needsBuild = $true }
            }
            if ($needsBuild) {
                Ensure-Toolchain
                Write-Host "Building release executable from source..."
                & cargo build --release
                if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
            }
            $sourceBinary = $srcExe
        } elseif (Test-Path $altExe) {
            $sourceBinary = $altExe
        } else {
            throw "Neither source Cargo.toml nor slap.exe found in $RootDir"
        }

        Stop-RunningSlap
        New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
        Copy-Item -Force $sourceBinary $InstalledExe
        Add-UserPathEntry $InstallDir

        $sceneSrc = Join-Path $RootDir "config\SLAP_OBS_SceneCollection.json"
        if (-not (Test-Path $sceneSrc)) {
            $sceneSrc = Join-Path $RootDir "SLAP_OBS_SceneCollection.json"
        }
        if (Test-Path $sceneSrc) {
            New-Item -ItemType Directory -Force -Path $ObsScenesDir | Out-Null
            Copy-Item -Force $sceneSrc (Join-Path $ObsScenesDir "SLAP_Broadcast.json")
            Write-Host "Installed OBS Scene Collection: $(Join-Path $ObsScenesDir 'SLAP_Broadcast.json')"
        }

        if (-not $NoShortcuts) {
            $desktop = [Environment]::GetFolderPath("Desktop")
            $startMenuDir = Join-Path ([Environment]::GetFolderPath("Programs")) "SLAP"
            New-Item -ItemType Directory -Force -Path $startMenuDir | Out-Null
            if (Test-Path $desktop) {
                New-Shortcut (Join-Path $desktop "SLAP Scoreboard.lnk") $InstalledExe $InstallDir "--no-caspar --tray --open" "SLAP Scoreboard Live Automation Platform"
            }
            New-Shortcut (Join-Path $startMenuDir "SLAP Scoreboard.lnk") $InstalledExe $InstallDir "--no-caspar --tray --open" "SLAP Scoreboard Live Automation Platform"
            New-Shortcut (Join-Path $startMenuDir "SLAP Built-in Simulator.lnk") $InstalledExe $InstallDir "--no-caspar --simulate --tray --open" "Launch SLAP in Simulator Mode"
            Write-Host "Desktop and Start Menu shortcuts updated."
        }

        if ($WithOBS) {
            Ensure-PortableOBS
        }

        Write-Host ""
        Write-Host "Deployed SLAP cleanly to: $InstalledExe"
    } finally {
        Pop-Location
    }
}

function Invoke-Package {
    Push-Location $RootDir
    try {
        Ensure-Toolchain
        & cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }

        $distDir = Join-Path $RootDir "dist"
        $stageDir = Join-Path $distDir "stage_zip"
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $stageDir
        New-Item -ItemType Directory -Force -Path $distDir, $stageDir | Out-Null

        $exeSrc = Join-Path $RootDir "target\release\slap.exe"
        $distExe = Join-Path $distDir "slap.exe"
        Copy-Item -Force $exeSrc $distExe
        Copy-Item -Force $exeSrc (Join-Path $stageDir "slap.exe")
        Copy-Item -Force (Join-Path $RootDir "config\SLAP_OBS_SceneCollection.json") (Join-Path $stageDir "SLAP_OBS_SceneCollection.json")
        Copy-Item -Force (Join-Path $RootDir "SLAP-Setup.bat") (Join-Path $stageDir "SLAP-Setup.bat")
        Copy-Item -Force (Join-Path $RootDir "slap-manage.ps1") (Join-Path $stageDir "slap-manage.ps1")
        Copy-Item -Force (Join-Path $RootDir "README.md") (Join-Path $stageDir "README.md")

        $zipPath = Join-Path $distDir "SLAP-v$Version-win64.zip"
        Remove-Item -Force -ErrorAction SilentlyContinue $zipPath
        Compress-Archive -Path (Join-Path $stageDir "*") -DestinationPath $zipPath -CompressionLevel Optimal
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $stageDir

        $h1 = (Get-FileHash $distExe -Algorithm SHA256).Hash.ToLowerInvariant()
        $h2 = (Get-FileHash $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
        Set-Content -Path (Join-Path $distDir "SHA256SUMS.txt") -Value @(
            "$h1  slap.exe"
            "$h2  SLAP-v$Version-win64.zip"
        )
        Write-Host "Packaged:"
        Write-Host "  $distExe ($([math]::Round((Get-Item $distExe).Length / 1MB, 2)) MB)"
        Write-Host "  $zipPath ($([math]::Round((Get-Item $zipPath).Length / 1MB, 2)) MB)"
    } finally {
        Pop-Location
    }
}

function Invoke-Update {
    Push-Location $RootDir
    try {
        if ((Test-Path (Join-Path $RootDir ".git")) -and (Get-Command git -ErrorAction SilentlyContinue)) {
            Write-Host "Pulling latest updates..."
            & git pull --ff-only
            if ($LASTEXITCODE -ne 0) { Write-Warning "git pull skipped or failed; continuing with local source." }
        }
        Invoke-Build
        Invoke-Deploy
    } finally {
        Pop-Location
    }
}

function Invoke-Doctor {
    Refresh-SessionPath
    Write-Host "=== SLAP Environment & Health Check ==="
    if (Get-Command rustc -ErrorAction SilentlyContinue) {
        Write-Host ("Rust:         " + (& rustc --version))
    } else {
        Write-Host "Rust:         NOT INSTALLED (only needed to compile from source)"
    }
    if (Test-Path $InstalledExe) {
        $vi = (Get-Item $InstalledExe).VersionInfo
        $hash = (Get-FileHash $InstalledExe -Algorithm SHA256).Hash.Substring(0, 12)
        Write-Host "Installed:    $InstalledExe (v$($vi.ProductVersion), sha256:$hash...)"
    } else {
        Write-Host "Installed:    Not installed to $InstallDir"
    }
    $running = Get-Process -Name "slap" -ErrorAction SilentlyContinue
    if ($running) {
        Write-Host ("Running PIDs: " + (($running | ForEach-Object { $_.Id }) -join ', '))
    } else {
        Write-Host "Running PIDs: none"
    }
    $obsFound = if (Test-Path $ObsExe) { $ObsExe } elseif (Test-Path "C:\Program Files\obs-studio\bin\64bit\obs64.exe") { "C:\Program Files\obs-studio\bin\64bit\obs64.exe" } else { "Not found" }
    Write-Host "OBS Studio:   $obsFound"
    Write-Host "OBS Scene:    $(if (Test-Path (Join-Path $ObsScenesDir 'SLAP_Broadcast.json')) { 'Installed (SLAP_Broadcast.json)' } else { 'Missing' })"
    $dbFile = Join-Path $DataDir "slap.db"
    Write-Host "SQLite DB:    $(if (Test-Path $dbFile) { "$dbFile ($([math]::Round((Get-Item $dbFile).Length / 1KB, 1)) KB)" } else { 'Not initialized yet (created on first run)' })"
    $ports = [System.IO.Ports.SerialPort]::GetPortNames()
    Write-Host ("COM Ports:    " + $(if ($ports.Count -gt 0) { $ports -join ', ' } else { 'None detected' }))
}

function Invoke-Uninstall {
    Stop-RunningSlap
    if (Test-Path $InstallDir) {
        Remove-Item -Recurse -Force $InstallDir
        Write-Host "Removed: $InstallDir"
    }
    Remove-UserPathEntry $InstallDir

    $desktopLnk = Join-Path ([Environment]::GetFolderPath("Desktop")) "SLAP Scoreboard.lnk"
    Remove-Item -Force -ErrorAction SilentlyContinue $desktopLnk

    $startMenuDir = Join-Path ([Environment]::GetFolderPath("Programs")) "SLAP"
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $startMenuDir

    if ($PurgeData -and (Test-Path $DataDir)) {
        Remove-Item -Recurse -Force $DataDir
        Write-Host "Purged user database & uploads: $DataDir"
    } elseif (Test-Path $DataDir) {
        Write-Host "Kept saved team/game database at $DataDir (re-run with -PurgeData to delete it)."
    }
    Write-Host "SLAP uninstall complete."
}

switch ($Action) {
    'build'     { Invoke-Build }
    'deploy'    { Invoke-Deploy }
    'install'   { Invoke-Deploy }
    'update'    { Invoke-Update }
    'package'   { Invoke-Package }
    'status'    { Invoke-Doctor }
    'doctor'    { Invoke-Doctor }
    'uninstall' { Invoke-Uninstall }
    'menu' {
        Write-Host ""
        Write-Host "SLAP v$Version Setup & Maintenance"
        Write-Host "  1. Install / Build & Deploy SLAP (Zero-Experience Setup)"
        Write-Host "  2. Install SLAP + Portable OBS Studio"
        Write-Host "  3. Update from Git & Redeploy"
        Write-Host "  4. Build & Test Only (cargo test + release)"
        Write-Host "  5. Package Standalone ZIP for Sharing (dist/)"
        Write-Host "  6. Run Doctor / Status Check"
        Write-Host "  7. Uninstall SLAP (Keeps Team/Game DB)"
        Write-Host "  0. Exit"
        $choice = Read-Host "Select option [1]"
        if ([string]::IsNullOrWhiteSpace($choice)) { $choice = '1' }
        switch ($choice) {
            '1' { Invoke-Deploy }
            '2' { $script:WithOBS = $true; Invoke-Deploy }
            '3' { Invoke-Update }
            '4' { Invoke-Build }
            '5' { Invoke-Package }
            '6' { Invoke-Doctor }
            '7' { Invoke-Uninstall }
            default { Write-Host "Exiting." }
        }
    }
}
