# Dot-source to use this checkout's optional ARM64 toolchain for this shell only.
$tools = Join-Path (Split-Path -Parent $PSScriptRoot) '.tools'
$rust = Join-Path $tools 'rust\bin'
$llvm = Join-Path $tools 'llvm\bin'
if ((Test-Path -LiteralPath "$rust\cargo.exe") -and (Test-Path -LiteralPath "$llvm\clang.exe")) {
    $env:CARGO_HOME = Join-Path $tools 'cargo'
    $env:Path = "$rust;$llvm;$env:Path"
} elseif (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'Install stable Rust and a matching Windows linker first.'
}
