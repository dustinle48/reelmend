# Prepares this computer to build Reelmend. Run it once after downloading the
# project, and again after moving the project folder.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

function Assert-Success($what) {
    if ($LASTEXITCODE -ne 0) { throw "$what failed." }
}

if (-not (Get-Command rustup -ErrorAction SilentlyContinue)) {
    throw 'Rust is missing. Install it from https://rustup.rs, open a new terminal and run this again.'
}
$toolchain = (Select-String -Path rust-toolchain.toml -Pattern '^channel = "(.+)"').Matches[0].Groups[1].Value
rustup toolchain install $toolchain --profile minimal --component clippy --component rustfmt --no-self-update
Assert-Success 'Installing the Rust toolchain'
$sysroot = rustc "+$toolchain" --print sysroot
Assert-Success 'Finding the Rust toolchain'

# rustc needs full paths here, so each computer gets its own file.
$config = @"
# Written by setup.ps1 for this computer. Not in git.
#
# Lets the self-contained toolchain link programs that call Windows directly:
# - its own dlltool.exe needs an assembler it doesn't include, so tools/dlltool
#   replaces it.
# - GNU ld drops imports when two libraries use the same DLL. LLVM's linker,
#   which the toolchain includes, merges them.
[target.x86_64-pc-windows-gnu]
linker = "$sysroot/lib/rustlib/x86_64-pc-windows-gnu/bin/rust-lld.exe"
rustflags = [
    "-C", "linker-flavor=ld.lld",
    "-C", "dlltool=$PSScriptRoot/tools/dlltool/target/release/dlltool.exe",
]
"@
New-Item -ItemType Directory -Force .cargo | Out-Null
# Not Set-Content: Windows PowerShell would write an encoding cargo can't read.
[IO.File]::WriteAllText("$PSScriptRoot\.cargo\config.toml", $config.Replace('\', '/') + "`n")

Push-Location tools/dlltool
cargo build --release
Pop-Location
Assert-Success 'Building tools/dlltool'

Write-Host 'Ready. Start the app with: cargo run --release'
