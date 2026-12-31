# Native Windows build for Niuterm x86 (no WSL, no bash):
# builds frontend, cross-compiles the static musl Rust binary with zig,
# verifies the ELF, stages the fnOS package, runs Windows fnpack and fixes
# package file permissions.
#
# Usage:
#   scripts-win\build-fpk.ps1
# Builds both variants (password-save and no-password-save).
# Environment:
#   PKG_VERSION        override version (default: VERSION file)
#   FNPACK_KEY / FNPACK_CERT  sign when both set, otherwise --nosign
# Output:
#   dist\Niuterm-<version>-x86-password-save.fpk
#   dist\Niuterm-<version>-x86.fpk
#   dist\SHA256SUMS
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression

$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$tools = Join-Path $root '.tools'
$pkgDir = Join-Path $root 'niuterm'
$frontendDir = Join-Path $root 'frontend'
$buildDir = Join-Path $root 'build'
$distDir = Join-Path $root 'dist'
$target = 'x86_64-unknown-linux-musl'
$staging = Join-Path $buildDir 'stage-x86'
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

function Invoke-Native {
    param([string]$FilePath, [string[]]$Arguments = @(), [string]$WorkingDirectory)
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        if ($WorkingDirectory) { Push-Location -LiteralPath $WorkingDirectory }
        & $FilePath @Arguments
        if ($LASTEXITCODE -ne 0) { throw "Command failed (exit $LASTEXITCODE): $FilePath $($Arguments -join ' ')" }
    } finally {
        if ($WorkingDirectory) { Pop-Location }
        $ErrorActionPreference = $prev
    }
}

function Get-Sha256Lower([string]$Path) {
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Copy-DirectoryContents([string]$Source, [string]$Destination) {
    if (-not (Test-Path -LiteralPath $Destination)) {
        New-Item -ItemType Directory -Path $Destination -Force | Out-Null
    }
    Get-ChildItem -LiteralPath $Source -Force | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination $Destination -Recurse -Force
    }
}

function Get-CheckedDownload([string]$Url, [string]$Destination, [string]$Sha256) {
    if (Test-Path -LiteralPath $Destination -PathType Leaf) {
        if ((Get-Sha256Lower $Destination) -eq $Sha256) { return }
    }
    New-Item -ItemType Directory -Path (Split-Path -Parent $Destination) -Force | Out-Null
    & curl.exe -fL --retry 3 --retry-all-errors -o $Destination $Url
    if ($LASTEXITCODE -ne 0) { throw "Download failed: $Url" }
    $actual = Get-Sha256Lower $Destination
    if ($actual -ne $Sha256) {
        Remove-Item -LiteralPath $Destination -Force -ErrorAction SilentlyContinue
        throw "SHA256 mismatch for $Url`: expected $Sha256, got $actual"
    }
}

function Find-GlobalTool([string[]]$Names) {
    foreach ($name in $Names) {
        $cmd = Get-Command $name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($cmd -and (Test-Path -LiteralPath $cmd.Source -PathType Leaf)) { return $cmd.Source }
    }
    return $null
}

function Resolve-Tool {
    param(
        [string]$EnvValue,
        [string[]]$CommandNames,
        [string[]]$LocalCandidates,
        [scriptblock]$Install
    )
    if ($EnvValue -and (Test-Path -LiteralPath $EnvValue -PathType Leaf)) { return $EnvValue }
    $global = Find-GlobalTool $CommandNames
    if ($global) { return $global }
    foreach ($candidate in $LocalCandidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
    }
    return (& $Install)
}

function Ensure-Tools {
    $script:zig = Resolve-Tool -EnvValue $env:ZIG -CommandNames @('zig.exe', 'zig') `
        -LocalCandidates @(
            (Join-Path $tools 'ziglang\ziglang\zig.exe'),
            (Join-Path $tools 'zig\zig.exe')
        ) -Install {
        $zigZip = Join-Path $tools 'zig-0.14.1-windows-x86_64.zip'
        Get-CheckedDownload 'https://ziglang.org/download/0.14.1/zig-x86_64-windows-0.14.1.zip' $zigZip `
            '554f5378228923ffd558eac35e21af020c73789d87afeabf4bfd16f2e6feed2c'
        $tmp = Join-Path $tools 'zig-extract'
        if (Test-Path $tmp) { Remove-Item $tmp -Recurse -Force }
        Expand-Archive -LiteralPath $zigZip -DestinationPath $tmp -Force
        $exe = Get-ChildItem -LiteralPath $tmp -Recurse -Filter 'zig.exe' | Select-Object -First 1
        if (-not $exe) { throw 'zig.exe missing after extraction' }
        $dest = Join-Path $tools 'zig'
        if (Test-Path $dest) { Remove-Item $dest -Recurse -Force }
        Move-Item -LiteralPath $exe.Directory.FullName -Destination $dest
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
        return (Join-Path $dest 'zig.exe')
    }

    $script:cargoZigbuild = Resolve-Tool -EnvValue $env:CARGO_ZIGBUILD -CommandNames @('cargo-zigbuild.exe', 'cargo-zigbuild') `
        -LocalCandidates @((Join-Path $tools 'cargo-zigbuild\cargo-zigbuild.exe')) -Install {
        $zip = Join-Path $tools 'cargo-zigbuild-windows.zip'
        Get-CheckedDownload 'https://github.com/rust-cross/cargo-zigbuild/releases/download/v0.25.1/cargo-zigbuild-x86_64-pc-windows-msvc.zip' $zip `
            '41f3d0b3c155c14d601e2c7a599b588de9e5b7a7ba57021a789d6b5164ba255a'
        Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $tools 'cargo-zigbuild') -Force
        return (Join-Path $tools 'cargo-zigbuild\cargo-zigbuild.exe')
    }

    $script:fnpack = Resolve-Tool -EnvValue $env:FNPACK -CommandNames @('fnpack.exe', 'fnpack') `
        -LocalCandidates @((Join-Path $tools 'fnpack.exe')) -Install {
        Get-CheckedDownload 'https://static2.fnnas.com/fnpack/fnpack-1.3.4-windows-amd64' (Join-Path $tools 'fnpack.exe') `
            '26c2b71a39c6dd27f466caac9798976d9e20e415e379087f7dbda6f28dd60dea'
        return (Join-Path $tools 'fnpack.exe')
    }

    foreach ($p in @($script:zig, $script:cargoZigbuild, $script:fnpack)) {
        if (-not (Test-Path -LiteralPath $p -PathType Leaf)) { throw "Required tool not found: $p" }
    }
}

function Test-ElfX86Static([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { throw "ERROR: ${Path}: not found" }
    $bytes = [System.IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $Path).Path)
    if ($bytes.Length -lt 64) { throw "ERROR: ${Path}: too small to be ELF64" }
    if ($bytes[0] -ne 0x7F -or $bytes[1] -ne 0x45 -or $bytes[2] -ne 0x4C -or $bytes[3] -ne 0x46) {
        throw "ERROR: ${Path}: not an ELF file"
    }
    if ($bytes[4] -ne 2) { throw "ERROR: ${Path}: expected 64-bit ELF" }
    if ($bytes[5] -ne 1) { throw "ERROR: ${Path}: expected little-endian ELF" }
    $machine = [BitConverter]::ToUInt16($bytes, 18)
    if ($machine -ne 62) { throw "ERROR: ${Path}: ELF machine is $machine, expected 62 (x86_64)" }
    $phoff = [BitConverter]::ToUInt64($bytes, 32)
    $phentsize = [BitConverter]::ToUInt16($bytes, 54)
    $phnum = [BitConverter]::ToUInt16($bytes, 56)
    for ($i = 0; $i -lt $phnum; $i++) {
        $off = $phoff + ([uint64]$i * [uint64]$phentsize)
        if ($off + 4 -gt [uint64]$bytes.Length) { throw "ERROR: ${Path}: invalid program header table" }
        if ([BitConverter]::ToUInt32($bytes, [int]$off) -eq 3) {
            throw "ERROR: ${Path}: dynamically linked (PT_INTERP present); expected static musl"
        }
    }
}

function Expand-GzipBytes([byte[]]$Data) {
    $input = New-Object System.IO.MemoryStream(, $Data)
    $gzip = New-Object System.IO.Compression.GZipStream($input, [System.IO.Compression.CompressionMode]::Decompress)
    $output = New-Object System.IO.MemoryStream
    try {
        $gzip.CopyTo($output)
        return ,$output.ToArray()
    } finally {
        $gzip.Dispose(); $input.Dispose(); $output.Dispose()
    }
}

function Compress-GzipBytes([byte[]]$Data) {
    $output = New-Object System.IO.MemoryStream
    $gzip = New-Object System.IO.Compression.GZipStream($output, [System.IO.Compression.CompressionLevel]::Optimal, $true)
    try {
        $gzip.Write($Data, 0, $Data.Length)
        $gzip.Dispose()
        return ,$output.ToArray()
    } finally {
        if ($gzip) { $gzip.Dispose() }
        $output.Dispose()
    }
}

function Write-OctalField([byte[]]$Header, [int]$Offset, [int]$Digits, [int]$Value) {
    $bytes = [System.Text.Encoding]::ASCII.GetBytes([Convert]::ToString($Value, 8).PadLeft($Digits, '0'))
    for ($i = 0; $i -lt $bytes.Length; $i++) { $Header[$Offset + $i] = $bytes[$i] }
    $Header[$Offset + $bytes.Length] = 0
}

function Repair-TarBytes {
    param([byte[]]$Tar, [scriptblock]$ModeSelector, [scriptblock]$ContentTransform)
    $out = New-Object System.IO.MemoryStream
    $pos = 0
    try {
        while ($true) {
            if ($pos + 512 -gt $Tar.Length) { throw 'Truncated tar archive' }
            $header = New-Object byte[] 512
            [System.Buffer]::BlockCopy($Tar, $pos, $header, 0, 512)
            $isZero = $true
            for ($i = 0; $i -lt 512; $i++) { if ($header[$i] -ne 0) { $isZero = $false; break } }
            if ($isZero) { $out.Write($Tar, $pos, $Tar.Length - $pos); break }

            $name = [System.Text.Encoding]::ASCII.GetString($header, 0, 100).TrimEnd([char]0)
            $prefix = [System.Text.Encoding]::ASCII.GetString($header, 345, 155).TrimEnd([char]0)
            $fullName = if ($prefix) { "$prefix/$name" } else { $name }
            $type = [char]$header[156]
            $sizeText = [System.Text.Encoding]::ASCII.GetString($header, 124, 12).Trim([char]0, ' ')
            $size = [Convert]::ToInt64($sizeText, 8)
            $dataStart = $pos + 512
            if ($dataStart + $size -gt $Tar.Length) { throw "Truncated tar entry: $fullName" }
            $data = New-Object byte[] ([int]$size)
            [System.Buffer]::BlockCopy($Tar, $dataStart, $data, 0, [int]$size)
            $sizePlusPad = [int64]$size + 511
            $pos = $dataStart + ($sizePlusPad - ($sizePlusPad % 512))

            $newMode = & $ModeSelector $fullName $type
            $newData = if ($ContentTransform -and $type -ne '5') { & $ContentTransform $fullName $data } else { $null }
            if ($null -ne $newMode) { Write-OctalField $header 100 7 ([int]$newMode) }
            if ($null -ne $newData) {
                $writeData = [byte[]]$newData
                Write-OctalField $header 124 11 $writeData.Length
            } else {
                $writeData = $data
            }

            for ($i = 148; $i -lt 156; $i++) { $header[$i] = 0x20 }
            $sum = 0
            for ($i = 0; $i -lt 512; $i++) { $sum += [int]$header[$i] }
            Write-OctalField $header 148 6 $sum
            $header[155] = 0x20

            $out.Write($header, 0, 512)
            if ($writeData.Length -gt 0) { $out.Write($writeData, 0, $writeData.Length) }
            $pad = (512 - ($writeData.Length % 512)) % 512
            if ($pad -gt 0) { $out.Write((New-Object byte[] $pad), 0, $pad) }
        }
        return ,$out.ToArray()
    } finally {
        $out.Dispose()
    }
}

function Repair-FpkPermissions([string]$Path) {
    # Windows fnpack writes every file as 0666; restore executable bits so
    # fnOS can run cmd/* and app/bin/niuterm after installing the FPK.
    $tarBytes = Expand-GzipBytes ([System.IO.File]::ReadAllBytes($Path))
    $fixedTar = Repair-TarBytes -Tar $tarBytes -ModeSelector {
        param($name, $type)
        if ($type -eq [char]'5' -or $name.StartsWith('cmd/')) { return 0x1ED } # 0755
        return 0x1A4 # 0644
    } -ContentTransform {
        param($name, [byte[]]$data)
        if ($name -ne 'app.tgz') { return $null }
        $innerTar = Expand-GzipBytes $data
        $innerFixed = Repair-TarBytes -Tar $innerTar -ModeSelector {
            param($innerName, $innerType)
            if ($innerType -eq [char]'5' -or $innerName -eq 'bin/niuterm') { return 0x1ED } # 0755
            return 0x1A4 # 0644
        }
        return ,([byte[]](Compress-GzipBytes $innerFixed))
    }
    [System.IO.File]::WriteAllBytes($Path, [byte[]](Compress-GzipBytes $fixedTar))
}

# --- 1. version & tools -----------------------------------------------------
$version = if ($env:PKG_VERSION) { $env:PKG_VERSION } else { ([System.IO.File]::ReadAllText((Join-Path $root 'VERSION')) -replace '\s+', '') }
if ($version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9]+)?$') {
    throw "ERROR: invalid VERSION '$version' (expected x.y.z or x.y.z-r)"
}
Ensure-Tools
Write-Host "==> Niuterm package version $version (x86)"
$npm = (Get-Command npm.cmd -ErrorAction SilentlyContinue).Source
if (-not $npm) { $npm = (Get-Command npm -ErrorAction Stop).Source }
$variants = @(
    [pscustomobject]@{ Key = 'password-save'; DisablePasswordSave = $false; Suffix = '-password-save' }
    [pscustomobject]@{ Key = 'no-password-save'; DisablePasswordSave = $true; Suffix = '' }
)
$sums = @()

foreach ($variant in $variants) {
    $disablePasswordSave = [bool]$variant.DisablePasswordSave
    $env:NIUTERM_DISABLE_PASSWORD_SAVE = if ($disablePasswordSave) { '1' } else { '0' }
    Write-Host "==> Building variant: $($variant.Key)"

    # --- 2. frontend --------------------------------------------------------
    Write-Host '==> Building frontend (frontend\dist)'
    if (-not (Test-Path -LiteralPath (Join-Path $frontendDir 'node_modules') -PathType Container)) {
        Invoke-Native $npm @('ci') $frontendDir
    }
    Invoke-Native $npm @('run', 'build') $frontendDir
    if (-not (Test-Path -LiteralPath (Join-Path $frontendDir 'dist\index.html') -PathType Leaf)) {
        throw 'ERROR: frontend build missing frontend\dist\index.html'
    }

    # --- 3. Rust static x86_64 musl binary ----------------------------------
    Write-Host "==> cargo zigbuild --release --target $target"
    $env:CARGO_ZIGBUILD_ZIG_PATH = $script:zig
    $cargoArgs = @('zigbuild', '--release', '--target', $target)
    if ($disablePasswordSave) { $cargoArgs += '--no-default-features' }
    Invoke-Native $script:cargoZigbuild $cargoArgs $root
    $bin = Join-Path $root "target\$target\release\niuterm"
    Test-ElfX86Static $bin
    Write-Host ("OK: {0} (x86_64, static, {1:N0} bytes)" -f $bin, (Get-Item -LiteralPath $bin).Length)

    # --- 4. stage fnOS package ----------------------------------------------
    Write-Host "==> Staging fnOS package: $staging"
    if (Test-Path -LiteralPath $staging) { Remove-Item -LiteralPath $staging -Recurse -Force }
    New-Item -ItemType Directory -Path $staging -Force | Out-Null
    Copy-DirectoryContents $pkgDir $staging
    $gitkeep = Join-Path $staging 'wizard\.gitkeep'
    if (Test-Path -LiteralPath $gitkeep) { Remove-Item -LiteralPath $gitkeep -Force }
    New-Item -ItemType Directory -Path (Join-Path $staging 'app\bin') -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $staging 'app\ui') -Force | Out-Null
    Copy-Item -LiteralPath $bin -Destination (Join-Path $staging 'app\bin\niuterm') -Force
    Copy-DirectoryContents (Join-Path $frontendDir 'dist') (Join-Path $staging 'app\ui')
    Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination $staging -Force
    Copy-Item -LiteralPath (Join-Path $root 'NOTICE') -Destination $staging -Force

    $manifest = Join-Path $staging 'manifest'
    $text = [System.IO.File]::ReadAllText($manifest)
    $text = [regex]::Replace($text, '(?m)^platform[ \t]*=.*$', 'platform      = x86')
    $text = [regex]::Replace($text, '(?m)^version[ \t]*=.*$', "version      = $version")
    [System.IO.File]::WriteAllText($manifest, $text, $utf8NoBom)

    # --- 5. fnpack + permissions repair -------------------------------------
    $fnpackArgs = @('build', '--nosign')
    if ($env:FNPACK_KEY -and $env:FNPACK_CERT) { $fnpackArgs = @('build', '--key', $env:FNPACK_KEY, '--cert', $env:FNPACK_CERT) }
    Write-Host "==> Invoking fnpack: $($script:fnpack) build"
    Invoke-Native $script:fnpack $fnpackArgs $staging
    $generated = Get-ChildItem -LiteralPath $staging -Filter '*.fpk' -File -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $generated) { throw 'ERROR: fnpack produced no .fpk file' }
    if (-not (Test-Path -LiteralPath $distDir)) { New-Item -ItemType Directory -Path $distDir -Force | Out-Null }
    $outPath = Join-Path $distDir "Niuterm-$version-x86$($variant.Suffix).fpk"
    Move-Item -LiteralPath $generated.FullName -Destination $outPath -Force
    Repair-FpkPermissions $outPath

    $hash = Get-Sha256Lower $outPath
    $sums += ("{0}  {1}" -f $hash, (Split-Path -Leaf $outPath))
    Write-Host '==> SHA256'
    Write-Host ("{0}  {1}" -f $hash, (Split-Path -Leaf $outPath))
    Write-Host "==> Done: $outPath"
}

$sumsPath = Join-Path $distDir 'SHA256SUMS'
[System.IO.File]::WriteAllText($sumsPath, (($sums -join "`n") + "`n"), $utf8NoBom)
Write-Host "==> SHA256SUMS: $sumsPath"
