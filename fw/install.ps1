[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [string]$Version = $env:OCELOT_VERSION,

    [string]$Prefix = $env:OCELOT_PREFIX,

    [string]$BinDir = $env:OCELOT_BIN_DIR,

    [string]$Source = $env:OCELOT_SOURCE,

    [string]$Ocelib = $env:OCELOT_OCELIB,

    [string]$Repo = $env:OCELOT_REPO
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

if (-not $Repo) { $Repo = 'ocelotlang/ocelot' }
if (-not $Prefix) {
    if (-not $env:LOCALAPPDATA) {
        throw 'LOCALAPPDATA is not set; pass -Prefix to choose an install directory.'
    }
    $Prefix = Join-Path $env:LOCALAPPDATA 'Programs\ocelot'
}
if (-not $BinDir) { $BinDir = Join-Path $Prefix 'bin' }

$asset = 'ocelot_win.c'
$archive = 'ocelot-windows-x86_64.zip'
if ($Version) {
    if (-not $Version.StartsWith('v')) { $Version = "v$Version" }
    $baseUrl = "https://github.com/$Repo/releases/download/$Version"
} else {
    $baseUrl = "https://github.com/$Repo/releases/latest/download"
}

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ('ocelot-install-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp -Force | Out-Null

try {
    $src = Join-Path $tmp $asset
    if ($Source) {
        if (-not (Test-Path -LiteralPath $Source -PathType Leaf)) {
            throw "source bundle not found: $Source"
        }
        $src = (Resolve-Path -LiteralPath $Source).Path
    } else {
        $url = "$baseUrl/$asset"
        Write-Host "downloading $url"
        Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $src
    }

    $ocelibSrc = $null
    if ($Ocelib) {
        if (-not (Test-Path -LiteralPath $Ocelib -PathType Container)) {
            throw "ocelib directory not found: $Ocelib"
        }
        $ocelibSrc = (Resolve-Path -LiteralPath $Ocelib).Path
    } elseif ($Source) {
        $scriptRoot = $PSScriptRoot
        if (-not $scriptRoot) {
            $scriptRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
        }
        $candidate = Join-Path (Split-Path -Parent $scriptRoot) 'ocelib'
        if (Test-Path -LiteralPath $candidate -PathType Container) {
            $ocelibSrc = (Resolve-Path -LiteralPath $candidate).Path
        } else {
            $cwdCandidate = Join-Path (Get-Location).Path 'ocelib'
            if (Test-Path -LiteralPath $cwdCandidate -PathType Container) {
                $ocelibSrc = (Resolve-Path -LiteralPath $cwdCandidate).Path
            } else {
                throw 'local ocelib not found; pass -Ocelib DIR or set OCELOT_OCELIB'
            }
        }
    } else {
        $zipPath = Join-Path $tmp $archive
        $url = "$baseUrl/$archive"
        Write-Host "downloading $url"
        Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $zipPath
        $unpack = Join-Path $tmp 'unpack'
        Expand-Archive -LiteralPath $zipPath -DestinationPath $unpack -Force
        $ocelibSrc = Join-Path $unpack 'ocelib'
        if (-not (Test-Path -LiteralPath $ocelibSrc -PathType Container)) {
            throw "$archive does not contain an ocelib directory"
        }
    }

    $candidates = @()
    if ($env:CC) { $candidates += $env:CC }
    $candidates += @('gcc.exe', 'gcc', 'x86_64-w64-mingw32-gcc.exe', 'x86_64-w64-mingw32-gcc')
    $cc = $null
    foreach ($candidate in $candidates) {
        $command = Get-Command $candidate -ErrorAction SilentlyContinue
        if ($command) {
            $cc = $command.Source
            break
        }
    }
    if (-not $cc) {
        throw 'MinGW-w64 gcc was not found. Install MSYS2/MinGW-w64 and make gcc available on PATH, or set CC.'
    }

    $built = Join-Path $tmp 'ocelot.exe'
    $ccArgs = @(
        '-std=c11', '-O2', '-w', '-fno-strict-aliasing',
        '-static', '-static-libgcc',
        '-o', $built, $src, '-lws2_32', '-lm'
    )
    Write-Host "compiling the self-hosted compiler with $cc"
    & $cc @ccArgs
    if ($LASTEXITCODE -ne 0) {
        throw "C compilation failed (exit $LASTEXITCODE)"
    }
    if (-not (Test-Path -LiteralPath $built -PathType Leaf)) {
        throw 'C compilation did not produce ocelot.exe'
    }

    & $built -v
    if ($LASTEXITCODE -ne 0) {
        throw "the built compiler failed to run (exit $LASTEXITCODE)"
    }

    New-Item -ItemType Directory -Path $BinDir -Force | Out-Null
    $dest = Join-Path $BinDir 'ocelot.exe'
    Move-Item -LiteralPath $built -Destination $dest -Force
    $ocelibDest = Join-Path $BinDir 'ocelib'
    if (Test-Path -LiteralPath $ocelibDest) {
        Remove-Item -LiteralPath $ocelibDest -Recurse -Force
    }
    Copy-Item -LiteralPath $ocelibSrc -Destination $ocelibDest -Recurse -Force
    Write-Host "installed ocelot to $dest"
    Write-Host "installed ocelib to $ocelibDest"

    $pathEntries = @()
    if ($env:Path) { $pathEntries = $env:Path -split ';' }
    if ($pathEntries -notcontains $BinDir) {
        Write-Host "note: add $BinDir to PATH to run ocelot from any shell"
    }
} finally {
    if (Test-Path -LiteralPath $tmp) {
        Remove-Item -LiteralPath $tmp -Recurse -Force
    }
}
