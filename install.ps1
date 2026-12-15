[CmdletBinding()]
param(
    [string]$Version = $(if ($env:AURORA_VERSION) { $env:AURORA_VERSION } else { "latest" }),
    [string]$Dir = $(if ($env:AURORA_INSTALL_DIR) { $env:AURORA_INSTALL_DIR } else { Join-Path $env:USERPROFILE ".local\bin" }),
    [switch]$Hooks = ($env:AURORA_HOOKS -eq "1"),
    [switch]$AllHooks = ($env:AURORA_ALL_HOOKS -eq "1"),
    [switch]$Service = ($env:AURORA_SERVICE -eq "1"),
    [switch]$Start = ($env:AURORA_START -eq "1"),
    [switch]$FromSource = ($env:AURORA_FROM_SOURCE -eq "1")
)

$ErrorActionPreference = "Stop"

$Repo = if ($env:AURORA_REPO) { $env:AURORA_REPO } else { "danielzabotti/aurora" }
$Target = "x86_64-pc-windows-msvc"
$Archive = "aurora-$Target.zip"

if ($Version -eq "latest") {
    $BaseUrl = "https://github.com/$Repo/releases/latest/download"
} else {
    $Tag = if ($Version.StartsWith("v")) { $Version } else { "v$Version" }
    $BaseUrl = "https://github.com/$Repo/releases/download/$Tag"
}

$TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("aurora-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null

function Install-FromSource {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw "cargo is required to build Aurora from source. Install Rust from https://rustup.rs"
    }
    $CargoRoot = Join-Path $TmpDir "cargo-root"
    if ($Version -ne "latest") {
        cargo install --git "https://github.com/$Repo.git" --tag $Version --locked --root $CargoRoot
    } else {
        cargo install --git "https://github.com/$Repo.git" --locked --root $CargoRoot
    }
    if ($LASTEXITCODE -ne 0) {
        throw "cargo install failed with exit code $LASTEXITCODE"
    }
    Copy-Item (Join-Path $CargoRoot "bin\aurora.exe") (Join-Path $TmpDir "aurora.exe") -Force
}

try {
    $Downloaded = $false
    if (-not $FromSource) {
        $ZipPath = Join-Path $TmpDir $Archive
        $ShaPath = Join-Path $TmpDir "$Archive.sha256"
        Write-Host "Downloading $Archive from $BaseUrl..."
        try {
            Invoke-WebRequest -Uri "$BaseUrl/$Archive" -OutFile $ZipPath -UseBasicParsing
            try {
                Invoke-WebRequest -Uri "$BaseUrl/$Archive.sha256" -OutFile $ShaPath -UseBasicParsing
                $Expected = ((Get-Content $ShaPath -Raw).Trim().Split()[0]).ToLowerInvariant()
                $Actual = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
                if ($Expected -and $Actual -ne $Expected) {
                    throw "Checksum mismatch for $Archive (expected $Expected, got $Actual)"
                }
            } catch {
                # Optional checksum skip only if .sha256 itself is absent
                if (Test-Path $ShaPath) { throw }
            }
            Unblock-File -Path $ZipPath -ErrorAction SilentlyContinue
            Expand-Archive -Path $ZipPath -DestinationPath $TmpDir -Force
            $Downloaded = $true
        } catch {
            Write-Warning "Prebuilt release asset not available at $BaseUrl/$Archive ($($_.Exception.Message))."
            if (Get-Command cargo -ErrorAction SilentlyContinue) {
                Write-Host "Falling back to building from source with cargo..."
                Install-FromSource
            } else {
                throw
            }
        }
    } else {
        Install-FromSource
    }

    $ExtractedExe = Join-Path $TmpDir "aurora.exe"
    if (-not (Test-Path $ExtractedExe)) {
        throw "Extracted package did not contain aurora.exe"
    }
    Unblock-File -Path $ExtractedExe -ErrorAction SilentlyContinue

    New-Item -ItemType Directory -Force -Path $Dir | Out-Null
    $Dest = Join-Path $Dir "aurora.exe"
    Copy-Item -Path $ExtractedExe -Destination $Dest -Force
    Unblock-File -Path $Dest -ErrorAction SilentlyContinue

    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $PathParts = if ($UserPath) { $UserPath.Split(";") | Where-Object { $_ } } else { @() }
    if ($PathParts -notcontains $Dir) {
        $NewPath = if ($UserPath) { "$Dir;$UserPath" } else { $Dir }
        [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
        $env:Path = "$Dir;$env:Path"
        Write-Host "Added $Dir to your User PATH."
    }

    $VerOut = & $Dest --version
    if ($Downloaded) {
        Write-Host "Installed $VerOut ($Target) to $Dest"
    } else {
        Write-Host "Installed $VerOut (from source) to $Dest"
    }

    if ($AllHooks) {
        & $Dest install all
    } elseif ($Hooks) {
        & $Dest install all --detected
    }

    if ($Service) {
        & $Dest service install
    } elseif ($Start) {
        & $Dest status *> $null
        if ($LASTEXITCODE -ne 0) {
            Start-Process -FilePath $Dest -WindowStyle Hidden
            Write-Host "Started Aurora overlay in the background."
        } else {
            Write-Host "Aurora overlay is already running."
        }
    }
} finally {
    Remove-Item -Recurse -Force -Path $TmpDir -ErrorAction SilentlyContinue
}
