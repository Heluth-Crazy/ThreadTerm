# Examples (splat the literal -- when calling a PowerShell script)
# ./cargo-qa.ps1 @('test','-p','threadterm-workbench','--','--test-threads=1')
# ./cargo-qa.ps1 @('clippy','-p','threadterm-workbench','--all-targets')
$ErrorActionPreference = 'Stop'
$native = (Resolve-Path "$PSScriptRoot/../..").Path
$scratch = 'D:/project/ThreadTerm/tt-qa-temp/gpui-workbench'
$workspace = Join-Path $scratch 'cargo-workspace'
New-Item -ItemType Directory -Force $workspace,"$scratch/build-temp" | Out-Null
foreach ($member in 'gpui-proto','threadterm-client','threadterm-protocol','threadterm-terminal','threadterm-workbench') {
    $link = Join-Path $workspace $member
    $source = Join-Path $native $member
    if (!(Test-Path -LiteralPath $link)) {
        New-Item -ItemType Junction -Path $link -Target $source | Out-Null
    } elseif ([IO.Path]::GetFullPath((Get-Item -LiteralPath $link).Target) -ne [IO.Path]::GetFullPath($source)) {
        throw "The QA workspace points to a different worktree: $link"
    }
}
Copy-Item -LiteralPath "$native/Cargo.toml" -Destination $workspace -Force
if (!(Test-Path "$workspace/Cargo.lock")) { Copy-Item -LiteralPath "$native/Cargo.lock" -Destination $workspace }
$env:CARGO_TARGET_DIR = "$native/gpui-proto/target"
$env:CARGO_BUILD_JOBS = '1'
$env:CARGO_PROFILE_DEV_DEBUG = 'line-tables-only'
$env:RUST_TEST_THREADS = $null
$env:TEMP = "$scratch/build-temp"
$env:TMP = $env:TEMP
$lock = 'D:/project/ThreadTerm/tt-par/lock.py'
Push-Location $workspace
try {
    python $lock acquire codex-workbench
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    try {
        while ((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory -lt 8MB) { Start-Sleep -Seconds 15 }
        & cargo @args
        $result = $LASTEXITCODE
    } finally {
        python $lock release codex-workbench
    }
} finally {
    Pop-Location
}
exit $result
