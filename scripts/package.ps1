# Gera dist\LineQuota-Setup-<versao>.exe: o instalador com janela propria (instala e atualiza), em Rust.
# Ordem: 1) compila o app; 2) compila o instalador embutindo o app; 3) copia para dist\.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$env:Path += ";$env:USERPROFILE\.cargo\bin"
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw 'cargo nao encontrado: instale o Rust em https://rustup.rs' }
# Assinatura (opcional, mas reduz falsos positivos de antivirus). Defina UMA das opcoes:
#   LQ_SIGN_THUMBPRINT = impressao digital de um certificado de code signing ja instalado (inclusive token/EV);
#   LQ_SIGN_PFX (+ LQ_SIGN_PFX_PASSWORD) = arquivo .pfx.
# LQ_SIGN_TIMESTAMP_URL muda o servidor de carimbo de hora (padrao: DigiCert). Sem nada definido, nao assina.
function Find-SignTool {
    $c = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($c) { return $c.Source }
    $kits = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
    if (Test-Path $kits) {
        $f = Get-ChildItem $kits -Recurse -Filter signtool.exe -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -match '\\x64\\' } | Sort-Object FullName -Descending | Select-Object -First 1
        if ($f) { return $f.FullName }
    }
    return $null
}
function Sign-File([string]$path) {
    if (-not ($env:LQ_SIGN_THUMBPRINT -or $env:LQ_SIGN_PFX)) { return }
    $tool = Find-SignTool
    if (-not $tool) { throw 'signtool.exe nao encontrado: instale o Windows SDK (componente "Signing Tools")' }
    $ts = if ($env:LQ_SIGN_TIMESTAMP_URL) { $env:LQ_SIGN_TIMESTAMP_URL } else { 'http://timestamp.digicert.com' }
    $sa = @('sign', '/fd', 'SHA256', '/tr', $ts, '/td', 'SHA256', '/d', 'Line Quota')
    if ($env:LQ_SIGN_THUMBPRINT) { $sa += @('/sha1', $env:LQ_SIGN_THUMBPRINT) }
    else { $sa += @('/f', $env:LQ_SIGN_PFX); if ($env:LQ_SIGN_PFX_PASSWORD) { $sa += @('/p', $env:LQ_SIGN_PFX_PASSWORD) } }
    & $tool @args $path
    if ($LASTEXITCODE -ne 0) { throw "falha ao assinar $path" }
    & $tool verify /pa $path
    if ($LASTEXITCODE -ne 0) { throw "assinatura invalida em $path" }
}
cargo build --release --locked -p line-quota
if ($LASTEXITCODE -ne 0) { throw 'falha no build do app' }
# O app e assinado antes de ser embutido: e o arquivo que o hook do Claude executa depois de instalado.
Sign-File (Resolve-Path target\release\line-quota.exe).Path
$env:LQ_PAYLOAD = (Resolve-Path target\release\line-quota.exe).Path
cargo build --release --locked -p line-quota-setup
if ($LASTEXITCODE -ne 0) { throw 'falha no build do instalador' }
$ver = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"(.+)"').Matches[0].Groups[1].Value
New-Item -ItemType Directory -Force dist | Out-Null
$setup = "dist\LineQuota-Setup-$ver.exe"
Copy-Item -Force target\release\LineQuota-Setup.exe $setup
Sign-File (Resolve-Path $setup).Path
if (-not ($env:LQ_SIGN_THUMBPRINT -or $env:LQ_SIGN_PFX)) { Write-Warning 'Instalador SEM assinatura (defina LQ_SIGN_THUMBPRINT ou LQ_SIGN_PFX).' }
Get-Item $setup | Select-Object Name, @{n='MB';e={[math]::Round($_.Length/1MB,2)}}, @{n='SHA256';e={(Get-FileHash $_.FullName).Hash}}
