# Release build of the firmware. Puts the Xtensa GCC linker on PATH for this process only.
# Never flashes: see README.md.
$ErrorActionPreference = 'Stop'
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $HOME '.rustup' }
$gcc = Join-Path $rustupHome 'toolchains\esp\xtensa-esp-elf\bin'
if (-not (Test-Path $gcc)) { throw "Xtensa GCC not found in $gcc (see README.md)" }
$old = $env:Path
Push-Location $PSScriptRoot
try {
    $env:Path = "$gcc;$env:Path"
    cargo build --release @args
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
}
finally {
    $env:Path = $old
    Pop-Location
}
