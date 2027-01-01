# Takes the Wi-Fi card, runs one radio test, and gives the card back.
# Wi-Fi is off while it runs. Run as administrator.
#
# Before the card is taken, a scheduled task is made that gives it back after
# -Minutes, and also when the PC starts, even if this window is closed.
param(
    [Parameter(Mandatory)][string]$Radio,
    [string]$Arguments = '',
    # Sends the Bluetooth signal that makes iPhones switch on their side.
    [string]$Bluetooth = '',
    [ValidateRange(1, 10)][int]$Minutes = 3
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$data = Join-Path $env:ProgramData 'Mdrop'
$log = Join-Path $root 'target\radio-test.log'
$guard = 'Mdrop give Wi-Fi back'
$job = 'Mdrop radio test'
$subject = 'CN=Mdrop driver (this PC only)'
$system = New-ScheduledTaskPrincipal -UserId 'S-1-5-18' -RunLevel Highest
$keepRunning = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable

function Write-Log($text) {
    $line = '{0:HH:mm:ss} {1}' -f (Get-Date), $text
    Write-Output $line
    Add-Content $log $line -Encoding utf8
}
Set-Content $log "Mdrop radio test $(Get-Date)" -Encoding utf8
trap { Write-Log "Stopped before the card was taken: $_"; exit 1 }

# 1. Everything needed to go back, kept where only administrators can change it.
New-Item $data -ItemType Directory -Force | Out-Null
& icacls $data /inheritance:r /grant '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-32-545:(OI)(CI)RX' | Out-Null
Copy-Item "$PSScriptRoot\wifi-restore.ps1" $data -Force
Copy-Item $Radio "$data\mdrop-radio.exe" -Force
Get-ChildItem "$root\target\downloads\firmware" -Filter *.ucode | Copy-Item -Destination $data -Force
$card = Get-PnpDevice -InstanceId 'PCI\VEN_8086&DEV_A0F0*' | Where-Object Present | Select-Object -First 1
$inf = (Get-PnpDeviceProperty -InstanceId $card.InstanceId -KeyName DEVPKEY_Device_DriverInfPath).Data
if (-not (Test-Path "$data\intel-driver\*.inf")) {
    New-Item "$data\intel-driver" -ItemType Directory -Force | Out-Null
    & pnputil /export-driver $inf "$data\intel-driver" | Out-Null
    if ($LASTEXITCODE) { throw "Intel's driver could not be saved, so the card was left alone." }
}
Write-Log "Saved Intel's driver ($inf)."

# Going back must work before there is anything to go back from.
& "$data\wifi-restore.ps1" -RemoveCertificate | ForEach-Object { Write-Log $_ }

# Runs the radio program as SYSTEM, which may lock memory for the card.
function Invoke-Radio($arguments, $until) {
    $run = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument "/c `"`"$data\mdrop-radio.exe`" $arguments > `"$data\radio.log`" 2>&1`"" -WorkingDirectory $data
    Register-ScheduledTask $job -Action $run -Principal $system -Settings $keepRunning -Force | Out-Null
    Start-ScheduledTask $job
    do { Start-Sleep 1 } while ((Get-ScheduledTask $job).State -eq 'Running' -and (Get-Date) -lt $until)
    Stop-ScheduledTask $job -ErrorAction SilentlyContinue
    $code = (Get-ScheduledTaskInfo $job).LastTaskResult
    Unregister-ScheduledTask $job -Confirm:$false
    Get-Content "$data\radio.log" -ErrorAction SilentlyContinue | ForEach-Object { Write-Log $_ }
    if ($code -ne 0) { throw "The radio program ended with code $code." }
}
Invoke-Radio 'memory' (Get-Date).AddMinutes(1)

# A sleeping phone can't be tested, so wait for it while Wi-Fi still works.
$signal = $null
if ($Bluetooth) {
    $signal = Start-Process $Bluetooth "$($Minutes * 60 + 90)" -WindowStyle Hidden -PassThru -RedirectStandardOutput "$data\bluetooth.log"
    Write-Log 'Waiting for the phone''s AirDrop signal.'
    $until = (Get-Date).AddSeconds(90)
    while (-not (Select-String 'AirDrop signal heard' "$data\bluetooth.log" -Quiet)) {
        if ((Get-Date) -gt $until -or $signal.HasExited) {
            Stop-Process -Id $signal.Id -ErrorAction SilentlyContinue
            Write-Log 'No AirDrop signal from a phone. Wi-Fi was not touched.'
            exit 2
        }
        Start-Sleep -Milliseconds 200
    }
    Write-Log 'The phone is awake.'
}

# 2. The guard, before anything is changed.
$restore = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -ExecutionPolicy Bypass -File `"$data\wifi-restore.ps1`" -RemoveCertificate"
$when = @((New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes($Minutes)), (New-ScheduledTaskTrigger -AtStartup))
Register-ScheduledTask $guard -Action $restore -Trigger $when -Principal $system -Settings $keepRunning -Force | Out-Null
Write-Log "If this stops working, Wi-Fi comes back by itself in $Minutes minutes."

$failed = $null
try {
    # 3. Sign the driver with a certificate that only this PC trusts.
    $package = "$data\driver"
    Remove-Item $package -Recurse -Force -ErrorAction SilentlyContinue
    Copy-Item "$root\target\driver\package" $package -Recurse
    $certificate = New-SelfSignedCertificate -Type CodeSigningCert -Subject $subject -CertStoreLocation Cert:\LocalMachine\My -KeyExportPolicy NonExportable -NotAfter (Get-Date).AddYears(10)
    $signature = Set-AuthenticodeSignature -FilePath "$package\mdrop_card.cat" -Certificate $certificate -HashAlgorithm SHA256
    $public = "$data\mdrop-driver.cer"
    Export-Certificate -Cert $certificate -FilePath $public | Out-Null
    # Without the private key, nobody can sign anything else that this PC trusts.
    Remove-Item "Cert:\LocalMachine\My\$($certificate.Thumbprint)" -DeleteKey
    Import-Certificate -FilePath $public -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
    Import-Certificate -FilePath $public -CertStoreLocation Cert:\LocalMachine\TrustedPublisher | Out-Null
    if (-not $signature.SignerCertificate) { throw 'The driver could not be signed.' }

    # 4. Take the card.
    Add-Type -Namespace Mdrop -Name Setup -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("newdev.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode, SetLastError = true)]
public static extern bool UpdateDriverForPlugAndPlayDevicesW(System.IntPtr window, string hardwareId, string inf, uint flags, out bool restart);
'@
    $restart = $false
    $force = 1
    $id = (Get-PnpDeviceProperty -InstanceId $card.InstanceId -KeyName DEVPKEY_Device_HardwareIds).Data[0]
    if (-not [Mdrop.Setup]::UpdateDriverForPlugAndPlayDevicesW([IntPtr]::Zero, $id, "$package\mdrop_card.inf", $force, [ref]$restart)) {
        throw "Windows refused the driver (error 0x{0:X8})." -f [Runtime.InteropServices.Marshal]::GetLastWin32Error()
    }
    Write-Log "Card taken. Restart needed: $restart"

    # 5. Run the test.
    Remove-Item "$data\awdl.pcap" -ErrorAction SilentlyContinue
    Invoke-Radio $Arguments (Get-Date).AddMinutes($Minutes).AddSeconds(-45)
} catch {
    $failed = $_
    Write-Log "Stopped: $_"
} finally {
    # 6. Give the card back, whatever happened.
    Stop-ScheduledTask $job -ErrorAction SilentlyContinue
    if ($signal) {
        Stop-Process -Id $signal.Id -ErrorAction SilentlyContinue
        Get-Content "$data\bluetooth.log" -ErrorAction SilentlyContinue | ForEach-Object { Write-Log "Bluetooth: $_" }
    }
    Copy-Item "$data\awdl.pcap" "$root\target" -ErrorAction SilentlyContinue
    Unregister-ScheduledTask $job -Confirm:$false -ErrorAction SilentlyContinue
    try {
        & "$data\wifi-restore.ps1" -RemoveCertificate | ForEach-Object { Write-Log $_ }
        Unregister-ScheduledTask $guard -Confirm:$false
    } catch {
        Write-Log "Giving the card back failed: $_ The guard will try again."
    }
}
if ($failed) { exit 1 }
