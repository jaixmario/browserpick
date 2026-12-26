$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

Write-Host "1/3 Running BrowserPick unit tests..." -ForegroundColor Cyan
cargo test
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "2/3 Building browserpick.exe (release)..." -ForegroundColor Cyan
cargo build --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "3/3 Testing & building browserpick-setup.exe (release)..." -ForegroundColor Cyan
Push-Location (Join-Path $root "installer")
cargo test
if ($LASTEXITCODE -ne 0) { Pop-Location; exit $LASTEXITCODE }
cargo build --release
if ($LASTEXITCODE -ne 0) { Pop-Location; exit $LASTEXITCODE }
Pop-Location

$dist = Join-Path $root "dist"
New-Item -ItemType Directory -Force -Path $dist | Out-Null
Copy-Item (Join-Path $root "target\release\browserpick.exe") (Join-Path $dist "browserpick.exe") -Force
Copy-Item (Join-Path $root "installer\target\release\browserpick-setup.exe") (Join-Path $dist "browserpick-setup.exe") -Force

Write-Host ""
Write-Host "Build complete!" -ForegroundColor Green
Get-ChildItem $dist | Select-Object Name, Length, FullName | Format-Table -AutoSize
