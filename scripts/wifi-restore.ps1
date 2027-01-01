# Gives the Wi-Fi card back to Intel's driver. Works without Mdrop, in Safe Mode
# and without internet. Run as administrator, or add -Check to only look.
param(
    [switch]$Check,
    # Also stop trusting the certificate made for Mdrop's driver.
    [switch]$RemoveCertificate
)
$ErrorActionPreference = 'Stop'
$data = Join-Path $env:ProgramData 'Mdrop'
$pnputil = Join-Path $env:SystemRoot 'System32\pnputil.exe'

function Get-Card {
    Get-PnpDevice -InstanceId 'PCI\VEN_8086&DEV_A0F0*' -ErrorAction SilentlyContinue |
        Where-Object Present | Select-Object -First 1
}
function Get-CardDriver($card) {
    (Get-PnpDeviceProperty -InstanceId $card.InstanceId -KeyName DEVPKEY_Device_Service).Data
}
function Test-Restored {
    $card = Get-Card
    [bool]($card -and $card.Status -eq 'OK' -and (Get-CardDriver $card) -like 'Netwtw*')
}
function Get-MdropPackage {
    Get-ChildItem (Join-Path $env:SystemRoot 'INF\oem*.inf') |
        Where-Object { Select-String -LiteralPath $_.FullName -Pattern 'mdrop_card\.cat' -Quiet }
}

$card = Get-Card
if (-not $card) { Write-Output 'The Intel AX201 card was not found.' }
else { Write-Output "Card: $($card.FriendlyName), driver $(Get-CardDriver $card), status $($card.Status)" }
$packages = @(Get-MdropPackage)
Write-Output "Mdrop driver packages installed: $($packages.Count)"
if ($Check) { exit [int](-not (Test-Restored)) }

$me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run this as administrator.'
}

# The radio program stops the card when it is closed; the driver does it if not.
Get-Process mdrop-radio -ErrorAction SilentlyContinue | Stop-Process -Force
foreach ($package in $packages) {
    & $pnputil /delete-driver $package.Name /uninstall /force | Out-Null
}
& $pnputil /scan-devices | Out-Null

for ($i = 0; $i -lt 30 -and -not (Test-Restored); $i++) {
    Start-Sleep 1
    if ($i -eq 8) {
        # Windows did not pick Intel's driver by itself: install the saved copy.
        Get-ChildItem (Join-Path $data 'intel-driver') -Filter *.inf -Recurse -ErrorAction SilentlyContinue |
            ForEach-Object { & $pnputil /add-driver $_.FullName /install | Out-Null }
    }
    if ($i -eq 16 -and ($card = Get-Card)) {
        & $pnputil /restart-device $card.InstanceId | Out-Null
    }
}

if ($RemoveCertificate) {
    Get-ChildItem Cert:\LocalMachine\My |
        Where-Object Subject -eq 'CN=Mdrop driver (this PC only)' |
        ForEach-Object { Remove-Item -Path "Cert:\LocalMachine\My\$($_.Thumbprint)" -DeleteKey }
    Get-ChildItem Cert:\LocalMachine\Root, Cert:\LocalMachine\TrustedPublisher, Cert:\LocalMachine\CA |
        Where-Object Subject -eq 'CN=Mdrop driver (this PC only)' | Remove-Item
}
if (-not (Test-Restored)) {
    throw 'Intel''s driver is not back yet. Restart the PC, then run this again.'
}
Write-Output 'Wi-Fi is back on Intel''s driver.'
