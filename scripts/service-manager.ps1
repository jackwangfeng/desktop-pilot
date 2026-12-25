#Requires -Version 5.1
# Runs as the interactive user. Never pass a password across the elevation boundary.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('Status','Install','Stop','Start','Resume','Quit','Edit','Remove')][string]$Mode,
    [string]$Address, [ValidateRange(1024,65535)][int]$Port=21118,
    [switch]$Rotate, [switch]$AllowControl, [switch]$SystemDesktop
)
$ErrorActionPreference='Stop'
$ProgressPreference='SilentlyContinue'
$name='DesktopPilotBroker'
if ($Mode -eq 'Status') {
    $svc=Get-CimInstance Win32_Service -Filter "Name='$name'"
    if (!$svc) { Write-Output '{"state":"absent"}'; exit 0 }
    $state=switch ($svc.State) {
        'Running' {'running'}
        'Stopped' {'stopped'}
        default {'pending'}
    }
    $endpoint=$null
    if ($state -eq 'running' -and $svc.ProcessId) {
        $tcp=Get-NetTCPConnection -OwningProcess $svc.ProcessId -State Listen -ErrorAction SilentlyContinue |
            Where-Object LocalAddress -Match '^[0-9.]+$' | Select-Object -First 1
        if ($tcp) { $endpoint="$($tcp.LocalAddress):$($tcp.LocalPort)" }
    }
    $pin=Get-Content -LiteralPath "$env:ProgramFiles\DesktopPilotBroker\fingerprint.txt" -ErrorAction SilentlyContinue
    if ($null -eq $pin -or $pin -notmatch '^[0-9a-f]{64}$') { $pin=$null } else { $pin=$pin.ToString() }
    $desktop='unknown'
    $system=$null
    $dir=Join-Path $env:ProgramFiles $name
    if ($state -eq 'running' -and (Get-Content "$dir\owner.sid" -ErrorAction SilentlyContinue) -eq [Security.Principal.WindowsIdentity]::GetCurrent().User.Value) {
        $system=Get-CimInstance Win32_Service -Filter "Name='DesktopPilotSystem'"
        $workers=Get-CimInstance Win32_Process -Filter "Name='pilot-service.exe'" -ErrorAction SilentlyContinue |
            Where-Object { $_.SessionId -gt 0 -and $_.ExecutablePath -eq "$dir\pilot-service.exe" }
        if ($system) {
            # Details of a system process are hidden from the user. Read its status file.
            $last=Get-Content "$dir\system.status" -ErrorAction SilentlyContinue
            $desktop=if ($system.State -eq 'Running' -and $last -eq 'running') {'running'} else {'missing'}
        }
        elseif ($workers.CommandLine -match ' --desktop$') { $desktop='running' }
        elseif ($workers.CommandLine -match ' --supervise$') { $desktop='starting' }
        else { $desktop='missing' }
    }
    @{state=$state;endpoint=$endpoint;pin=$pin;desktop=$desktop;system=[bool]$system} | ConvertTo-Json -Compress
    exit 0
}
$script=Join-Path $PSScriptRoot 'windows-service.ps1'
if (!(Test-Path -LiteralPath $script -PathType Leaf)) { exit 21 }
$arguments='-NoProfile -ExecutionPolicy RemoteSigned -File "'+$script+'" -Mode '+$Mode
if ($Mode -eq 'Edit') {
    $arguments+=" -OwnerSid $([Security.Principal.WindowsIdentity]::GetCurrent().User.Value) -Port $Port"
    if ($Rotate) { $arguments+=' -Rotate' }
}
if ($Mode -eq 'Resume') {
    $arguments+=" -OwnerSid $([Security.Principal.WindowsIdentity]::GetCurrent().User.Value)"
}
if ($Mode -eq 'Install') {
    if (!(Test-Path -LiteralPath "$PSScriptRoot\pilot-service.exe" -PathType Leaf)) { exit 21 }
    if ($Address -notmatch '^(10\.|192\.168\.|172\.(1[6-9]|2[0-9]|3[01])\.)[0-9.]+$' -or
        ([ipaddress]$Address).ToString() -cne $Address) { exit 22 }
    if (Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue) { exit 23 }
    $owner=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $arguments+=" -Address $Address -Port $Port -OwnerSid $owner"
    $arguments+=if ($SystemDesktop) {' -SystemDesktop'} else {' -AtLogon'}
    if ($AllowControl) { $arguments+=' -AllowControl' }
}
try {
    $child=Start-Process -FilePath "$PSHOME\powershell.exe" -ArgumentList $arguments -Verb RunAs -PassThru -Wait
    exit $child.ExitCode
} catch {
    if ($_.Exception.NativeErrorCode -eq 1223 -or $_.Exception.InnerException.NativeErrorCode -eq 1223) {exit 24}
    throw
}
