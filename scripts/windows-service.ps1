#Requires -Version 5.1
#Requires -RunAsAdministrator
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('Install','Status','Stop','Start','Resume','Quit','Edit','Remove')][string]$Mode,
    [string]$Address, [ValidateRange(1024,65535)][int]$Port=21118,
    [switch]$Rotate, [switch]$AllowControl, [switch]$AtLogon, [switch]$SystemDesktop, [string]$RelayId, [string]$OwnerSid
)
$ErrorActionPreference='Stop'
$name='DesktopPilotBroker'
$task='DesktopPilot Console Agent'
$system='DesktopPilotSystem'
$dir=Join-Path $env:ProgramFiles $name
$exe=Join-Path $dir 'pilot-service.exe'
$account=[Security.Principal.WindowsIdentity]::GetCurrent()
$sid=$account.User.Value
if ($OwnerSid -and $OwnerSid -ne $sid) {exit 25}
$state=Join-Path $dir 'identity\status.json'
function Set-BrokerPermissions([string[]]$Options) {
    & icacls.exe @Options | Out-Null
    if ($LASTEXITCODE) { throw 'Cannot protect service files' }
}
function Show-BrokerStatus {
    Get-Service $name | Format-List Name,Status,StartType
    if (Get-SystemDesktop) {
        Get-Service $system | Format-List Name,Status,StartType
        Get-Content "$dir\system.status" -ErrorAction SilentlyContinue
    }
    if ((Get-Service $name).Status -eq 'Running' -and (Test-Path $state)) {
        Get-Content -Raw $state | ConvertFrom-Json | Format-List ok,address,fingerprint,error
    }
    Get-Process pilot-service -ErrorAction SilentlyContinue | Format-List Id,SessionId
}
function Get-SystemDesktop {
    # Never manage a service of the same name that this installer did not create.
    $svc=Get-CimInstance Win32_Service -Filter "Name='$system'"
    if (!$svc) { return $false }
    if ($svc.PathName -ne ('"'+$exe+'" --system-service')) { throw 'Not the expected system desktop service' }
    return $true
}
function Stop-Broker([switch]$KeepStartup) {
    if (Get-SystemDesktop) { Stop-Service $system }
    if (Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue) {
        if (!$KeepStartup) { Disable-ScheduledTask -TaskName $task | Out-Null }
        Stop-ScheduledTask -TaskName $task
    }
    Stop-Service $name
    Get-Process pilot-service -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe -and $_.SessionId -gt 0 } | Stop-Process
}
# Only rotate the verifier or port. Keep the service account, startup grants
# and identity intact. The desktop worker never needs to be reconfigured.
function Wait-Listener([int]$Number,[string]$Ip) {
    for ($i=0;$i -lt 12;$i++) {
        $svc=Get-CimInstance Win32_Service -Filter "Name='$name'"
        if ($svc.State -eq 'Running' -and $svc.ProcessId -and
            (Get-NetTCPConnection -State Listen -LocalPort $Number -LocalAddress $Ip -OwningProcess $svc.ProcessId -ErrorAction SilentlyContinue)) {return $true}
        Start-Sleep -Milliseconds 350
    }
    return $false
}
function Edit-Connection {
    if ((Get-Content "$dir\owner.sid") -ne $sid) { exit 25 }
    $lock=[IO.File]::Open("$dir\settings.lock",'OpenOrCreate','ReadWrite','None')
    $stage=Join-Path $dir ([guid]::NewGuid().ToString('N'))
    $file="$dir\sharing.json"
    $backup="$dir\sharing.previous"
    try {
        if (Test-Path $backup) {throw 'Pending settings recovery'}
        $cfg=Get-Content -Raw $file | ConvertFrom-Json
        if ($cfg.version -ne 1 -or !$cfg.fixed -or !$cfg.startup.ip) {throw 'Unsupported settings'}
        $old=[int]$cfg.port
        if ($Port -ne $old -and (Get-NetTCPConnection -State Listen -LocalPort $Port -ea 0)) {exit 23}
        if (!$Rotate -and $Port -eq $old) {return}
        New-Item -ItemType Directory $stage | Out-Null
        if ($Rotate) {
            $secret=Read-Host 'New service password (12-128 characters)' -AsSecureString
            $repeat=Read-Host 'Confirm new password' -AsSecureString
            $first=[Runtime.InteropServices.Marshal]::SecureStringToBSTR($secret)
            $second=[Runtime.InteropServices.Marshal]::SecureStringToBSTR($repeat)
            $encoding=$OutputEncoding
            try {
                if ($secret.Length -lt 12 -or $secret.Length -gt 128 -or $secret.Length -ne $repeat.Length) {exit 26}
                for ($i=0;$i -lt $secret.Length;$i++) {
                    if ([Runtime.InteropServices.Marshal]::ReadInt16($first,2*$i) -ne [Runtime.InteropServices.Marshal]::ReadInt16($second,2*$i)) {exit 26}
                }
                Copy-Item -LiteralPath $exe -Destination $stage
                $OutputEncoding=New-Object Text.UTF8Encoding($false)
                @{op='save';password=[Runtime.InteropServices.Marshal]::PtrToStringBSTR($first);port=$Port;autoPort=$false;startup=$cfg.startup} | ConvertTo-Json -Depth 5 -Compress | & "$stage\pilot-service.exe" --provision-stdin
                if ($LASTEXITCODE) {exit 26}
                $cfg.fixed=(Get-Content -Raw "$stage\sharing.json"|ConvertFrom-Json).fixed
            } finally {
                $OutputEncoding=$encoding
                [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($first)
                [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($second)
                $secret.Dispose()
                $repeat.Dispose()
            }
        }
        $cfg.port=$Port
        [IO.File]::WriteAllText("$stage\next.json",($cfg|ConvertTo-Json -Depth 6 -Compress))
        $svc=Get-Service $name
        if ($svc.Status -notin @('Running','Stopped')) {throw 'Service busy'}
        $running=$svc.Status -eq 'Running'
        if ($running) {Stop-Service $name}
        try {
            [IO.File]::Replace("$stage\next.json",$file,$backup)
            if ($running) {
                Start-Service $name
                if (!(Wait-Listener $Port $cfg.startup.ip)) {throw 'Bind failed'}
            }
        } catch {
            if ($running) {Stop-Service $name}
            if (Test-Path $backup) {[IO.File]::Replace($backup,$file,"$stage\rejected.json")}
            if ($running) {
                Start-Service $name
                if (!(Wait-Listener $old $cfg.startup.ip)) {throw 'Restore failed'}
            }
            exit 30
        }
        Remove-Item -LiteralPath $backup -Force
    } finally {
        $lock.Dispose()
        if (Test-Path $stage) {Remove-Item -LiteralPath $stage -Recurse -Force}
    }
}
if ($Mode -ne 'Install') {
    $expected='"'+$exe+'" --service'
    if ((Get-CimInstance Win32_Service -Filter "Name='$name'").PathName -ne $expected) {throw 'Not the expected broker installation'}
    switch ($Mode) {
        'Status' { Show-BrokerStatus }
        'Edit' { Edit-Connection }
        'Quit' {
            Stop-Broker -KeepStartup
            if ((Get-Service $name).Status -ne 'Stopped' -or
                ((Get-SystemDesktop) -and (Get-Service $system).Status -ne 'Stopped')) { exit 29 }
        }
        'Stop' {
            Stop-Broker
            Set-Service $name -StartupType Disabled
            if (Get-SystemDesktop) { Set-Service $system -StartupType Disabled }
        }
        'Resume' {
            # Start only the existing limited task. Never enable a disabled service or task.
            if ((Get-Service $name).Status -ne 'Running' -or (Get-Content "$dir\owner.sid") -ne $sid) { exit 27 }
            if (Get-SystemDesktop) {
                if ((Get-Service $system).StartType -eq 'Disabled') { exit 27 }
                Restart-Service $system
                for ($i=0;$i -lt 20;$i++) {
                    Start-Sleep -Milliseconds 250
                    if ((Get-Content "$dir\system.status" -ErrorAction SilentlyContinue) -eq 'running') { return }
                }
                exit 28
            }
            $job=Get-ScheduledTask -TaskName $task -TaskPath '\' -ErrorAction SilentlyContinue
            if (!$job -or $job.State -ne 'Ready' -or $job.Principal.RunLevel -ne 'Limited' -or
                $job.Principal.LogonType -ne 'Interactive' -or @($job.Actions).Count -ne 1 -or
                $job.Actions[0].Execute -ne $exe -or $job.Actions[0].Arguments -cne '--supervise') { exit 27 }
            $user=$job.Principal.UserId
            if ($user -ne $sid -and ([Security.Principal.NTAccount]::new($user)).Translate([Security.Principal.SecurityIdentifier]).Value -ne $sid) { exit 27 }
            function DesktopRunning {
                Get-CimInstance Win32_Process -Filter "Name='pilot-service.exe'" |
                    Where-Object { $_.SessionId -gt 0 -and $_.ExecutablePath -eq $exe -and $_.CommandLine -match ' --desktop$' }
            }
            if (DesktopRunning) { exit 27 }
            Start-ScheduledTask -InputObject $job
            for ($i=0;$i -lt 20;$i++) {
                Start-Sleep -Milliseconds 250
                if (DesktopRunning) { return }
            }
            exit 28
        }
        'Start' {
            Set-Service $name -StartupType Automatic
            Start-Service $name
            if (Get-SystemDesktop) {
                Set-Service $system -StartupType Automatic
                Start-Service $system
            }
            if (Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue) {
                Enable-ScheduledTask -TaskName $task | Out-Null
                Start-ScheduledTask -TaskName $task
            }
            Show-BrokerStatus
        }
        'Remove' {
            Stop-Broker
            if (Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue) {
                Unregister-ScheduledTask -TaskName $task -Confirm:$false
            }
            if (Get-SystemDesktop) {
                sc.exe delete $system
                if ($LASTEXITCODE) { throw 'System desktop service removal failed' }
            }
            sc.exe delete $name
            if ($LASTEXITCODE) { throw 'Service removal failed' }
            Remove-Item -LiteralPath $dir -Recurse -Force
        }
    }
    return
}
if ($sid -notmatch '^S-1-5-21-' -or !$Address -or !(Get-NetIPAddress -IPAddress $Address -AddressFamily IPv4)) { throw 'Provide the exact local LAN IPv4 address' }
if ($RelayId -and $RelayId -notmatch '^[1-9][0-9]{8}$') { throw 'Expected a dedicated nine-digit relay ID' }
if ($SystemDesktop -and $AtLogon) { throw 'Choose either -SystemDesktop or -AtLogon' }
if ((Test-Path $dir) -or (Get-Service $name,$system -ErrorAction SilentlyContinue) -or (Get-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue)) { throw 'Existing installation or name conflict' }
if (Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue) { throw 'Port in use. Stop existing sharing or select a separate port.' }
Write-Host "Service endpoint $Address on TCP $Port. Desktop owner $($account.Name). Control=$AllowControl. Share at logon=$AtLogon. Relay=$RelayId"
if ($SystemDesktop) {
    Write-Warning 'System mode shares the login screen, lock screen, UAC and security prompts, for every account on this computer. Anyone with the password can see them, and operate them if control is allowed. Use a long, unique password on a trusted LAN only.'
}
Write-Host 'Use a dedicated password. The service has a separate certificate. No firewall change will be made.'
$secret=Read-Host 'New DesktopPilot service password (12-128 characters)' -AsSecureString
if ($secret.Length -lt 12 -or $secret.Length -gt 128) {exit 26}
if ($OwnerSid) {
    $repeat=Read-Host 'Confirm DesktopPilot service password' -AsSecureString
    $first=[Runtime.InteropServices.Marshal]::SecureStringToBSTR($secret)
    $second=[Runtime.InteropServices.Marshal]::SecureStringToBSTR($repeat)
    try {
        if ($secret.Length -ne $repeat.Length) {exit 26}
        for ($i=0; $i -lt $secret.Length; $i++) {
            if ([Runtime.InteropServices.Marshal]::ReadInt16($first,2*$i) -ne [Runtime.InteropServices.Marshal]::ReadInt16($second,2*$i)) {exit 26}
        }
    } finally {
        [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($first)
        [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($second)
        $repeat.Dispose()
    }
}
New-Item $dir -ItemType Directory | Out-Null
$registered=$false
$createdTask=$false
$createdSystem=$false
try {
    Set-BrokerPermissions @($dir,'/inheritance:r','/grant:r','*S-1-5-18:(OI)(CI)F','*S-1-5-32-544:(OI)(CI)F','*S-1-5-19:(OI)(CI)RX',"*${sid}:(OI)(CI)RX")
    New-Item "$dir\identity" -ItemType Directory | Out-Null
    Set-BrokerPermissions @("$dir\identity",'/inheritance:r','/grant:r','*S-1-5-18:(OI)(CI)F','*S-1-5-32-544:(OI)(CI)F','*S-1-5-19:(OI)(CI)M')
    Copy-Item -LiteralPath "$PSScriptRoot\pilot-service.exe" -Destination $exe
    Set-Content -Encoding ascii "$dir\owner.sid" $sid
    # Read by the broker at start. Only administrators can create it.
    if ($SystemDesktop) { Set-Content -Encoding ascii "$dir\system-desktop" 'v1' }
    if ($RelayId) { Set-Content -Encoding ascii "$dir\device-id" $RelayId }
    $bstr=[Runtime.InteropServices.Marshal]::SecureStringToBSTR($secret)
    $encoding=$OutputEncoding
    try {
        $OutputEncoding=New-Object Text.UTF8Encoding($false)
        @{op='save';password=[Runtime.InteropServices.Marshal]::PtrToStringBSTR($bstr);port=$Port;autoPort=$false;startup=@{ip=$Address;control=$AllowControl.IsPresent;relay=[bool]$RelayId}} | ConvertTo-Json -Depth 4 -Compress | & $exe --provision-stdin
        if ($LASTEXITCODE) {throw 'Invalid service settings'}
    } finally {
        [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr)
        $secret.Dispose()
        $OutputEncoding=$encoding
    }
    $credential=New-Object System.Management.Automation.PSCredential('NT AUTHORITY\LocalService',(New-Object System.Security.SecureString))
    New-Service -Name $name -BinaryPathName ('"'+$exe+'" --service') -DisplayName 'DesktopPilot Broker' -StartupType Automatic -Credential $credential | Out-Null
    $registered=$true
    sc.exe failure $name reset= 86400 actions= restart/5000/restart/15000/restart/60000
    if ($LASTEXITCODE) {throw 'Cannot configure service recovery'}
    Start-Service $name
    for ($i=0;$i -lt 30 -and !(Test-Path $state);$i++) {Start-Sleep -Milliseconds 300}
    if (!(Test-Path $state) -or (Get-Content -Raw $state|ConvertFrom-Json).ok -ne $true) {throw 'Broker did not bind. Check the IP and port.'}
    # Expose only the public TLS fingerprint to the desktop owner.
    $pin=(Get-Content -Raw $state | ConvertFrom-Json).fingerprint
    if ($pin -notmatch '^[0-9a-f]{64}$') {throw 'Missing service fingerprint'}
    Set-Content -Encoding ascii "$dir\fingerprint.txt" $pin
    if ($AtLogon) {
        $a=New-ScheduledTaskAction -Execute $exe -Argument '--supervise'
        $p=New-ScheduledTaskPrincipal -UserId $sid -LogonType Interactive -RunLevel Limited
        $t=New-ScheduledTaskTrigger -AtLogOn -User $account.Name
        $s=New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
        Register-ScheduledTask -TaskName $task -Action $a -Principal $p -Trigger $t -Settings $s | Out-Null
        $createdTask=$true
        Start-ScheduledTask $task
    } elseif ($SystemDesktop) {
        New-Service -Name $system -BinaryPathName ('"'+$exe+'" --system-service') -DisplayName 'DesktopPilot System Desktop' -Description 'Shares protected desktops with authenticated DesktopPilot viewers. No network access of its own.' -StartupType Automatic | Out-Null
        $createdSystem=$true
        sc.exe failure $system reset= 86400 actions= restart/5000/restart/15000/restart/60000
        if ($LASTEXITCODE) {throw 'Cannot configure system desktop recovery'}
        Start-Service $system
    } else { Write-Host "To share, run as the selected console user: & '$exe' --desktop" }
    Show-BrokerStatus
} catch {
    if ($createdTask) {Unregister-ScheduledTask -TaskName $task -Confirm:$false}
    if ($createdSystem) { Stop-Service $system -ErrorAction SilentlyContinue; sc.exe delete $system }
    if ($registered) { Stop-Service $name -ErrorAction SilentlyContinue; sc.exe delete $name }
    Remove-Item -LiteralPath $dir -Recurse -Force
    throw
}
