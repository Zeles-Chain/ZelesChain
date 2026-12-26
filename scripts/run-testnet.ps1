# ZELES Testnet lokal native Windows (tanpa WSL/Ubuntu).
#
# Menjalankan: 4 validator PoS BFT + RPC + faucet + frontend statis
# (wallet, explorer, halaman awal). Semua lokal di 127.0.0.1.
# Data dan kunci testnet lokal ada di .devnet\ (ter-gitignore).
#
# Penggunaan (PowerShell, dari folder repo):
#   .\scripts\run-testnet.ps1            # build seperlunya lalu jalankan
#   .\scripts\run-testnet.ps1 -Reset     # hapus data lama, genesis baru
#   .\scripts\run-testnet.ps1 -NoBuild   # lewati build
# Atau klik dua kali run-testnet.bat di folder repo.
#
# Port dapat diubah lewat env: ZELES_DEVNET_RPC_BASE (default 26656,
# RPC validator 1..4 = base+1..base+4), ZELES_DEVNET_P2P_BASE (27655),
# ZELES_STATIC_PORT (18080), FAUCET_PORT (18081).
# Prasyarat: Rust (rustup) + target wasm32-unknown-unknown, Node.js 22+.
param(
    [switch]$Reset,
    [switch]$NoBuild,
    [switch]$Help
)
$ErrorActionPreference = "Stop"

if ($Help) {
    Get-Content $PSCommandPath -TotalCount 20 | ForEach-Object { $_ -replace '^# ?', '' }
    exit 0
}

$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

function Get-EnvOrDefault($Name, $Default) {
    $value = [Environment]::GetEnvironmentVariable($Name)
    if ([string]::IsNullOrWhiteSpace($value)) { return $Default }
    return $value
}

$DataDir = Get-EnvOrDefault "ZELES_DEVNET_DATA" (Join-Path $Root ".devnet")
$RpcBase = [int](Get-EnvOrDefault "ZELES_DEVNET_RPC_BASE" "26656")
$P2pBase = [int](Get-EnvOrDefault "ZELES_DEVNET_P2P_BASE" "27655")
$StaticPort = [int](Get-EnvOrDefault "ZELES_STATIC_PORT" "18080")
$FaucetPort = [int](Get-EnvOrDefault "FAUCET_PORT" "18081")

foreach ($tool in @("cargo", "node", "npm")) {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        Write-Host "Butuh '$tool' di PATH. Install Rust dari https://rustup.rs dan Node.js 22+ dari https://nodejs.org, lalu buka terminal baru." -ForegroundColor Red
        exit 1
    }
}

function RpcUrl($Index) { return "http://127.0.0.1:$($RpcBase + $Index)" }
function P2pAddr($Index) { return "127.0.0.1:$($P2pBase + $Index)" }

$script:Processes = @()

function Stop-Devnet {
    if ($script:Processes.Count -eq 0) { return }
    Write-Host ""
    Write-Host "Menghentikan devnet ZELES..."
    foreach ($proc in $script:Processes) {
        try {
            if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue }
        } catch { }
    }
    foreach ($proc in $script:Processes) {
        try { $proc.WaitForExit(5000) | Out-Null } catch { }
    }
    $script:Processes = @()
    Write-Host "Devnet berhenti. Data tetap di $DataDir (hapus dengan -Reset)."
}

function Wait-Http($Url, $Label, $LogFile) {
    for ($i = 0; $i -lt 100; $i++) {
        try {
            Invoke-WebRequest -Uri $Url -UseBasicParsing -TimeoutSec 2 | Out-Null
            return
        } catch {
            Start-Sleep -Milliseconds 200
        }
    }
    Write-Host "$Label gagal start; log:" -ForegroundColor Red
    if (Test-Path $LogFile) { Get-Content $LogFile -Tail 40 }
    throw "$Label tidak menjawab di $Url"
}

function Start-Logged($FilePath, $Arguments, $LogName) {
    $log = Join-Path $DataDir "logs\$LogName.log"
    $err = Join-Path $DataDir "logs\$LogName.err.log"
    # Kutip argumen yang mengandung spasi (path Windows sering begitu).
    $quoted = $Arguments | ForEach-Object {
        if ($_ -match '\s') { '"' + $_ + '"' } else { $_ }
    }
    $proc = Start-Process -FilePath $FilePath -ArgumentList $quoted `
        -WorkingDirectory $Root -NoNewWindow -PassThru `
        -RedirectStandardOutput $log -RedirectStandardError $err
    $script:Processes += $proc
    return $proc
}

try {
    if ($Reset) {
        # Pengaman: hanya hapus folder data di dalam repo.
        $resolvedData = [IO.Path]::GetFullPath($DataDir)
        $resolvedRoot = [IO.Path]::GetFullPath($Root)
        if (-not $resolvedData.StartsWith($resolvedRoot, [StringComparison]::OrdinalIgnoreCase)) {
            throw "ZELES_DEVNET_DATA di luar repo; reset ditolak demi keamanan: $resolvedData"
        }
        Write-Host "== Reset data devnet di $DataDir =="
        if (Test-Path $DataDir) { Remove-Item $DataDir -Recurse -Force }
    }
    New-Item -ItemType Directory -Force -Path (Join-Path $DataDir "keys") | Out-Null
    New-Item -ItemType Directory -Force -Path (Join-Path $DataDir "logs") | Out-Null

    if (-not $NoBuild) {
        Write-Host "== Build node + CLI =="
        cargo build --release -p zeles-node -p zeles-cli
        if ($LASTEXITCODE -ne 0) { throw "cargo build node/CLI gagal" }
        Write-Host "== Build core kripto WASM untuk SDK/wallet =="
        Push-Location (Join-Path $Root "packages\sdk-ts")
        try {
            npm run build:wasm
            if ($LASTEXITCODE -ne 0) { throw "build WASM SDK gagal" }
        } finally { Pop-Location }
        Write-Host "== Build contoh contract (counter, token, AMM, NFT, faucet) =="
        foreach ($example in @("hello-counter", "zrc20-token", "amm-swap", "zrc721-nft", "wzel", "faucet")) {
            Push-Location (Join-Path $Root "examples\$example")
            try {
                cargo build --target wasm32-unknown-unknown --release
                if ($LASTEXITCODE -ne 0) { throw "build contoh $example gagal" }
            } finally { Pop-Location }
        }
    }

    $NodeExe = Join-Path $Root "target\release\zeles-node.exe"
    $CliExe = Join-Path $Root "target\release\zeles.exe"
    if (-not (Test-Path $NodeExe) -or -not (Test-Path $CliExe)) {
        throw "binary belum ada; jalankan tanpa -NoBuild"
    }
    if (-not (Test-Path (Join-Path $Root "packages\sdk-ts\wasm\zeles_wasm_bg.wasm"))) {
        throw "artefak WASM SDK belum ada; jalankan tanpa -NoBuild"
    }

    Write-Host "== Kunci jaringan testnet lokal =="
    foreach ($name in @("v1", "v2", "v3", "v4", "faucet", "demo")) {
        $keyFile = Join-Path $DataDir "keys\$name.sk"
        if (-not (Test-Path $keyFile)) {
            # Seed phrase akun devnet sengaja tidak dicetak; file kunci cukup lokal.
            & $CliExe key new $keyFile | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "gagal membuat kunci $name" }
        }
    }
    $AddrFaucet = (& $CliExe key address (Join-Path $DataDir "keys\faucet.sk")).Trim()
    $AddrDemo = (& $CliExe key address (Join-Path $DataDir "keys\demo.sk")).Trim()
    Write-Host "faucet: $AddrFaucet"
    Write-Host "genesis: $AddrDemo"

    $GenesisFile = Join-Path $DataDir "genesis.json"
    if (-not (Test-Path $GenesisFile)) {
        Write-Host "== Genesis: 4 validator, faucet, akun genesis; supply tepat 1 miliar ZEL =="
        function KeyInfo($Name) {
            $out = & $CliExe key show (Join-Path $DataDir "keys\$Name.sk")
            $fields = @{}
            foreach ($line in $out) {
                $parts = $line -split ': ', 2
                if ($parts.Count -eq 2) { $fields[$parts[0]] = $parts[1].Trim() }
            }
            return @{ address = $fields["Alamat"]; publicKey = $fields["Public key"] }
        }
        $ZEL = [long]1000000000
        $validators = @()
        $allocations = @()
        [long]$total = 0
        for ($i = 1; $i -le 4; $i++) {
            $v = KeyInfo "v$i"
            $validators += [ordered]@{ address = $v.address; public_key = $v.publicKey; stake = [string]([long]5000000 * $ZEL) }
            $allocations += [ordered]@{ address = $v.address; amount = [string]([long]10000000 * $ZEL) }
            $total += [long]10000000 * $ZEL
        }
        $allocations += [ordered]@{ address = (KeyInfo "faucet").address; amount = [string]([long]200000000 * $ZEL) }
        $total += [long]200000000 * $ZEL
        $allocations += [ordered]@{ address = (KeyInfo "demo").address; amount = [string]([long]760000000 * $ZEL) }
        $total += [long]760000000 * $ZEL
        if ($total -ne [long]1000000000 * $ZEL) { throw "total genesis $total != 1 miliar ZEL" }
        $genesis = [ordered]@{
            chain_id = "zeles-testnet-1"
            allocations = $allocations
            validators = $validators
            params = [ordered]@{
                # Devnet lokal: unbonding dipercepat agar staking bisa dites cepat.
                unbonding_secs = 60
                fee_reward_bps = 8000
                double_sign_slash_bps = 500
                downtime_jail_threshold = 10
            }
        }
        $genesis | ConvertTo-Json -Depth 6 | Set-Content -Path $GenesisFile -Encoding UTF8
        Write-Host "genesis.json tertulis (total tepat 1.000.000.000 ZEL)"
    }

    for ($i = 1; $i -le 4; $i++) {
        $nodeData = Join-Path $DataDir "data$i"
        if (-not (Test-Path $nodeData)) {
            & $NodeExe init --data-dir $nodeData --genesis $GenesisFile | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "init validator $i gagal" }
        }
    }

    Write-Host "== Rakit frontend statis di $DataDir\www =="
    $Www = Join-Path $DataDir "www"
    $env:ZELES_RPC_URL = RpcUrl 1
    $env:ZELES_FAUCET_URL = "http://127.0.0.1:$FaucetPort"
    node scripts/build-frontend.mjs $Www
    if ($LASTEXITCODE -ne 0) { throw "build frontend gagal" }

    Write-Host "== Start 4 validator =="
    for ($i = 1; $i -le 4; $i++) {
        $peers = @()
        for ($other = 1; $other -le 4; $other++) {
            if ($other -ne $i) { $peers += P2pAddr $other }
        }
        $args = @(
            "run",
            "--data-dir", (Join-Path $DataDir "data$i"),
            "--listen", "127.0.0.1:$($RpcBase + $i)",
            "--p2p-listen", (P2pAddr $i),
            "--peers", ($peers -join ","),
            "--validator-key", (Join-Path $DataDir "keys\v$i.sk"),
            "--block-time-ms", "1000",
            "--round-timeout-ms", "3000"
        )
        Start-Logged $NodeExe $args "node$i" | Out-Null
        Wait-Http "$(RpcUrl $i)/health" "validator $i" (Join-Path $DataDir "logs\node$i.err.log")
        Write-Host "validator $i hidup, RPC $(RpcUrl $i)"
    }

    Write-Host "== Start faucet =="
    $env:ZELES_RPC = RpcUrl 1
    $env:FAUCET_PORT = [string]$FaucetPort
    $env:FAUCET_KEY_FILE = Join-Path $DataDir "keys\faucet.sk"
    $env:FAUCET_STATE_FILE = Join-Path $DataDir "faucet-state.json"
    if (-not $env:FAUCET_COOLDOWN_SECS) { $env:FAUCET_COOLDOWN_SECS = "60" }
    $env:FAUCET_CONFIG_FILE = Join-Path $DataDir "swap-config.json"
    Start-Logged "node" @("apps/faucet/server.mjs") "faucet" | Out-Null
    Wait-Http "http://127.0.0.1:$FaucetPort/api/status" "faucet" (Join-Path $DataDir "logs\faucet.err.log")

    Write-Host "== Seed token ZUSD/WZEL/WBTC + pool Swap dalam =="
    $env:SEED_KEY_FILE = Join-Path $DataDir "keys\demo.sk"
    $env:SWAP_CONFIG_OUT = Join-Path $DataDir "swap-config.json"
    node scripts/seed-swap.mjs
    if ($LASTEXITCODE -ne 0) { throw "seed swap gagal" }

    Write-Host "== Deploy faucet contract on-chain (idempotent) =="
    node scripts/deploy-faucet.mjs
    if ($LASTEXITCODE -ne 0) { throw "deploy faucet contract gagal" }
    Copy-Item (Join-Path $DataDir "swap-config.json") (Join-Path $Www "swap-config.json") -Force

    Write-Host "== Start frontend statis =="
    Start-Logged "node" @("scripts/static-server.mjs", $Www, [string]$StaticPort) "static" | Out-Null
    Wait-Http "http://127.0.0.1:$StaticPort/" "frontend" (Join-Path $DataDir "logs\static.err.log")

    Write-Host ""
    Write-Host "============================================================"
    Write-Host "ZELES TESTNET"
    Write-Host "============================================================"
    Write-Host "Halaman awal : http://127.0.0.1:$StaticPort/"
    Write-Host "Web wallet   : http://127.0.0.1:$StaticPort/wallet/"
    Write-Host "Explorer     : http://127.0.0.1:$StaticPort/explorer/"
    Write-Host "Faucet       : http://127.0.0.1:$FaucetPort/"
    Write-Host "RPC          : $(RpcUrl 1)  (validator lain: $(RpcUrl 2) $(RpcUrl 3) $(RpcUrl 4))"
    Write-Host "Akun genesis : $AddrDemo (760.000.000 ZEL)"
    Write-Host "Faucet       : $AddrFaucet (200.000.000 ZEL, klaim 10 ZEL)"
    Write-Host ""
    Write-Host "Coba: buka wallet -> buat wallet 24 kata -> klaim faucet -> kirim ZEL ->"
    Write-Host "tab Swap untuk ZEL/WZEL/WBTC/ZUSD -> lihat di explorer -> delegate ke validator."
    Write-Host ""
    Write-Host "Tekan Ctrl-C untuk berhenti. Data tersimpan; jalankan dengan -Reset"
    Write-Host "untuk mulai dari genesis baru."
    Write-Host "============================================================"

    # Tunggu sampai Ctrl-C atau salah satu proses mati.
    while ($true) {
        foreach ($proc in $script:Processes) {
            if ($proc.HasExited) {
                throw "salah satu proses devnet berhenti (pid $($proc.Id)); cek log di $DataDir\logs\"
            }
        }
        Start-Sleep -Seconds 2
    }
} finally {
    Stop-Devnet
}
