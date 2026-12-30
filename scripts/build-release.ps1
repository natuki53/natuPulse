<#
.SYNOPSIS
  natuPulse の配布物（ZIP・MSI・EXE セットアップ・SHA256SUMS.txt）を dist/ に作る。

.DESCRIPTION
  1. 素材検査（cargo xtask check-assets）
  2. リリースビルド（x86_64-pc-windows-msvc）
  3. approved のキャラクターだけを配置（cargo xtask stage）
  4. ZIP（ポータブル版）
  5. MSI（WiX v5、ユーザー単位・管理者権限不要）
  6. EXE セットアップ（WiX Burn）
  7. SHA256SUMS.txt

  署名はしない。正式配布で署名する手順は docs/RELEASING.md を参照。
  このスクリプトは公開・アップロードを一切行わない。

.EXAMPLE
  ./scripts/build-release.ps1
#>
param(
    [string]$OutDir = 'dist',
    [switch]$SkipInstallers
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

function Invoke-Step([string]$name, [scriptblock]$block) {
    Write-Host "==> $name" -ForegroundColor Cyan
    # Windows PowerShell 5.1 は外部コマンドの標準エラー出力（cargo の進捗表示など）をエラー扱いにすることがあるため、
    # 成否は終了コードだけで判定する。
    $ErrorActionPreference = "Continue"
    & $block
    if ($LASTEXITCODE -ne 0) { throw "$name failed (exit $LASTEXITCODE)" }
}

$meta = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
$version = ($meta.packages | Where-Object name -eq 'natupulse-app').version
if (-not $version) { throw 'could not read the version from cargo metadata' }
Write-Host "natuPulse $version"
# MSI の ProductVersion は数字だけなので、プレリリース部分（-beta.1 など）を除く。
$msiVersion = $version -replace '[-+].*$', ''

$dist = Join-Path $root $OutDir
$stage = Join-Path $dist 'stage'
New-Item -ItemType Directory -Force $dist | Out-Null
Get-ChildItem $dist -File | Remove-Item -Force

Invoke-Step 'check assets' { cargo xtask check-assets }
# 依存クレートのソースの絶対パス（ユーザー名を含む）を実行ファイルに残さない。
# この環境変数は .cargo/config.toml の rustflags を置き換えるため、crt-static も指定する。
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
$env:CARGO_ENCODED_RUSTFLAGS = @(
    '-C', 'target-feature=+crt-static',
    "--remap-path-prefix=$cargoHome=cargo",
    "--remap-path-prefix=$root=natuPulse"
) -join [char]0x1f
try {
    Invoke-Step 'build (release)' { cargo build --release --locked -p natupulse-app }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
}
Invoke-Step 'stage approved files' { cargo xtask stage $stage }

Write-Host '==> check for build-machine paths' -ForegroundColor Cyan
$profilePath = [regex]::Escape($env:USERPROFILE)
foreach ($exe in Get-ChildItem $stage -Recurse -Filter 'natuPulse*.exe') {
    $bytes = [IO.File]::ReadAllBytes($exe.FullName)
    foreach ($encoding in [Text.Encoding]::GetEncoding(28591), [Text.Encoding]::Unicode) {
        if ($encoding.GetString($bytes) -match "(?i)$profilePath") {
            throw "$($exe.Name) contains a path under $env:USERPROFILE"
        }
    }
}

$base = "natuPulse-$version-x64"
$zip = Join-Path $dist "$base.zip"
Write-Host '==> zip' -ForegroundColor Cyan
$items = Get-ChildItem $stage -Force | Where-Object Name -ne '.natupulse-stage'
Compress-Archive -Path $items.FullName -DestinationPath $zip -CompressionLevel Optimal

if (-not $SkipInstallers) {
    Invoke-Step 'restore WiX' { dotnet tool restore }
    # 拡張はユーザーの WiX キャッシュ（~/.wix/extensions）に入れ、DLL のパスを直接渡す。
    # WixToolset.Bal.wixext 5.0.2 は DLL 名が WixToolset.BootstrapperApplications.wixext.dll で、
    # 名前での指定（-ext WixToolset.Bal.wixext）では見つからないため。
    function Get-WixExtension([string]$id) {
        $dir = Join-Path $env:USERPROFILE ".wix\extensions\$id\5.0.2\wixext5"
        if (-not (Test-Path $dir)) {
            dotnet tool run wix extension add -g "$id/5.0.2" | Out-Host
        }
        $dll = Get-ChildItem $dir -Filter '*.wixext.dll' -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $dll) { throw "WiX extension $id was not found in $dir" }
        $dll.FullName
    }
    $balExt = Get-WixExtension 'WixToolset.Bal.wixext'
    $msi = Join-Path $dist "$base.msi"
    Invoke-Step 'build MSI' {
        dotnet tool run wix build packaging/wix/Package.wxs -arch x64 `
            -d "Version=$msiVersion" -d "StageDir=$stage" -d "RepoRoot=$root" `
            -o $msi
    }
    $exe = Join-Path $dist "$base-setup.exe"
    Invoke-Step 'build EXE setup' {
        dotnet tool run wix build packaging/wix/Bundle.wxs -arch x64 `
            -ext $balExt `
            -d "Version=$version" -d "MsiPath=$msi" -d "RepoRoot=$root" `
            -o $exe
    }
    Get-ChildItem $dist -Filter '*.wixpdb' | Remove-Item -Force
}

Write-Host '==> SHA256SUMS.txt' -ForegroundColor Cyan
$lines = Get-ChildItem $dist -File | Where-Object Name -ne 'SHA256SUMS.txt' | Sort-Object Name | ForEach-Object {
    '{0}  {1}' -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant(), $_.Name
}
[IO.File]::WriteAllText((Join-Path $dist 'SHA256SUMS.txt'), (($lines -join "`n") + "`n"), (New-Object Text.UTF8Encoding($false)))

Get-ChildItem $dist -File | Select-Object Name, @{ n = 'KB'; e = { [math]::Round($_.Length / 1KB) } } | Format-Table -AutoSize
