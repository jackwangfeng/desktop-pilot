# Windows PowerShell 5.1+ or PowerShell 7. Preserve stdin for the native tool.
$ErrorActionPreference = 'Stop'
if ($args.Count -eq 0 -or $args[0] -in @('-h', '--help')) {
    Write-Output 'dp.ps1 doctor | cli | agent | resident | mcp [native arguments...]'
    exit 0
}
$tool = $args[0]
$nativeArgs = @($args | Select-Object -Skip 1)
$tools = @('cli', 'agent', 'resident', 'mcp')
if (($tool -notin $tools -and $tool -ne 'doctor') -or
    ($tool -eq 'doctor' -and $nativeArgs.Count -ne 0)) { throw 'Invalid DesktopPilot command' }
if ($nativeArgs -match 'pilot\+ai://') { throw 'Use --invite-stdin for AI invitations' }
if ($env:DESKTOP_PILOT_BIN) {
    if ($env:DESKTOP_PILOT_BIN -notmatch '^[A-Za-z]:[\\/]') { throw 'Use an absolute local DESKTOP_PILOT_BIN path' }
    $roots = @($env:DESKTOP_PILOT_BIN)
} else {
    $roots = @("$env:LOCALAPPDATA\DesktopPilot", "$env:ProgramFiles\DesktopPilot")
    $found = Get-Command pilot-agent.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($found -and $found.DirectoryName -ne $PWD.Path) { $roots += $found.DirectoryName }
}
foreach ($root in $roots) {
    $missing = @($tools | Where-Object { -not (Test-Path -LiteralPath (Join-Path $root "pilot-$_.exe") -PathType Leaf) })
    if ($missing.Count -ne 0) { continue }
    if ($tool -eq 'doctor') {
        $usage = (& (Join-Path $root 'pilot-cli.exe') --help) -join "`n"
        $supportsPassword = ($LASTEXITCODE -eq 0 -and $usage.Contains('--password-stdin') -and $usage.Contains('--fingerprint'))
        $hint = if ($supportsPassword) { 'Verify --fingerprint, then use cli --password-stdin session. No AI invitation needed.' } else { 'Upgrade the local CLI to 0.18.5+ for password login. Do not use a password as an invitation.' }
        $data = & (Join-Path $root 'pilot-agent.exe') --capabilities
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        @{platform='win32'; bin=$root; cli_password_login=$supportsPassword; cli_remote_desktop=$usage.Contains('--password-stdin --desktop'); desktop_guide=$usage.Contains('Desktop guide:'); desktop_controls=$usage.Contains('mode=controls'); cli_app_actions=$usage.Contains('open_app, focus_window, wait_window'); desktop_guard=$(if ($usage.Contains('Desktop guide: target-v1')) { 'target-v1' }); cli_desktop_keepalive=$usage.Contains('Desktop keepalive:'); cli_ssh_jump=$false; login_hint=$hint; tools=$tools; capabilities=($data | ConvertFrom-Json)} | ConvertTo-Json -Depth 16 -Compress
        exit 0
    }
    $exe = Join-Path $root "pilot-$tool.exe"
    if ($MyInvocation.ExpectingInput) {
        $OutputEncoding = New-Object System.Text.UTF8Encoding($false)
        $input | & $exe @nativeArgs
    } else {
        & $exe @nativeArgs
    }
    exit $LASTEXITCODE
}
throw 'Set DESKTOP_PILOT_BIN to the trusted folder containing all four DesktopPilot tools'
