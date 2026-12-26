@echo off
rem ZELES testnet lokal native Windows (tanpa WSL/Ubuntu).
rem Prasyarat sekali saja: Rust (rustup) + Node.js 22+, lihat JALANKAN-DI-PC.md
setlocal
cd /d "%~dp0"
where cargo >nul 2>nul
if errorlevel 1 (
  echo Rust belum ada. Install dari https://rustup.rs lalu buka terminal baru.
  echo Panduan lengkap: JALANKAN-DI-PC.md
  pause
  exit /b 1
)
where node >nul 2>nul
if errorlevel 1 (
  echo Node.js belum ada. Install Node.js 22+ dari https://nodejs.org
  echo Panduan lengkap: JALANKAN-DI-PC.md
  pause
  exit /b 1
)
echo Menjalankan ZELES... wallet: http://127.0.0.1:18080/wallet/
echo Tekan Ctrl-C di jendela ini untuk berhenti. Data tetap tersimpan.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\run-testnet.ps1" %*
pause
