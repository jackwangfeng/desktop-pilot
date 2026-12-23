# Run from an unlocked Windows lab session, with the three binaries in Bin.
param(
    [string]$Bin = ".",
    [Parameter(Mandatory)][string]$Output,
    [ValidateSet("primary","secondary")][string]$Display = "secondary",
    [ValidateSet("dxgi","idd","codec")][string[]]$Readers = @("dxgi"),
    [ValidateSet("small","large")][string[]]$Sizes = @("small","large"),
    [ValidateSet(60,90,120)][int[]]$Rates = @(60,90,120)
)
$ErrorActionPreference = "Stop"
if ($Display -eq "primary" -and ($Readers -contains "idd" -or $Readers -contains "codec")) {
    throw "The lab driver only reads its own secondary output"
}
$binPath = (Resolve-Path $Bin).Path
$folder = (New-Item -ItemType Directory -Path $Output).FullName
foreach ($reader in $Readers) {
    foreach ($size in $Sizes) {
        foreach ($rate in $Rates) {
            $tag = $reader.Substring(0,1) + $size.Substring(0,1).ToUpper() + $rate
            if ($size -eq "small") { $tag = $tag.Replace("S","s") }
            $read = Join-Path $folder "r$tag"
            $move = Join-Path $folder "m$tag"
            $err = Join-Path $folder "stderr-$tag"
            $exe = "idd_reader.exe"
            $options = @("--short","--$size")
            if ($reader -eq "codec") { $options += "--roundtrip" }
            if ($reader -eq "dxgi") {
                $exe = "dxgi_marker.exe"
                $options = @("--$Display","--$size")
            }
            $proc = Start-Process (Join-Path $binPath $exe) -ArgumentList $options -PassThru -NoNewWindow -RedirectStandardOutput $read -RedirectStandardError $err
            Start-Sleep -Milliseconds 1000
            if (!$proc.HasExited) {
                $draw = Start-Process (Join-Path $binPath "marker.exe") -ArgumentList @($rate,"--$Display","--$size") -Wait -PassThru -NoNewWindow -RedirectStandardOutput $move
                if ($draw.ExitCode -ne 0) { throw "Marker failed for $tag" }
            }
            if (!$proc.WaitForExit(12000)) { throw "Reader timeout for $tag" }
            $proc.WaitForExit()
            if ($proc.ExitCode -ne 0 -or !(Test-Path $move)) {
                throw "Capture failed for $tag. Inspect $err and $read"
            }
            if ($reader -eq "codec") { Get-Content $err | Add-Content -Encoding Ascii $read }
            Write-Output "Finished $tag"
        }
    }
}
