# Guard: interop crates must stay MIT OR Apache-2.0 with no AGPL workspace deps.
$ErrorActionPreference = "Stop"
Set-Location (Split-Path -Parent $PSScriptRoot)
python (Join-Path $PSScriptRoot "check-permissive-crates.py")
exit $LASTEXITCODE
