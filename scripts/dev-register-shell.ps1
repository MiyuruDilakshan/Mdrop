# Adds or removes "Share with Mdrop" in File Explorer for the current user.
# For development only: the installer will do this later.
param(
    [switch]$Remove,
    [ValidateSet('debug', 'release')][string]$Build = 'debug'
)
$ErrorActionPreference = 'Stop'

$classes = 'HKCU:\Software\Classes'
$clsid = '{6F0E7C1B-2B5D-4B0A-9D3C-5A1C7E84D2F6}'
$class = "$classes\CLSID\$clsid"
$verb = "$classes\AllFilesystemObjects\shell\Mdrop"

foreach ($key in $class, $verb) {
    if (Test-Path -LiteralPath $key) { Remove-Item -LiteralPath $key -Recurse }
}
if ($Remove) { 'Share with Mdrop was removed.'; return }

$folder = Join-Path (Split-Path $PSScriptRoot) "target\$Build"
$dll = Join-Path $folder 'mdrop_shell.dll'
$exe = Join-Path $folder 'mdrop.exe'
foreach ($file in $dll, $exe) {
    if (-not (Test-Path -LiteralPath $file)) { throw "$file is missing. Build Mdrop first." }
}

New-Item "$class\InprocServer32" -Force -Value $dll | Out-Null
New-ItemProperty "$class\InprocServer32" ThreadingModel -Value Apartment | Out-Null
New-Item $verb -Force -Value 'Share with Mdrop' | Out-Null
New-ItemProperty $verb ExplorerCommandHandler -Value $clsid | Out-Null
New-ItemProperty $verb Icon -Value $exe | Out-Null
# Without this, Explorer hides the entry when more than 15 items are selected.
New-ItemProperty $verb MultiSelectModel -Value Player | Out-Null
'Share with Mdrop was added. On Windows 11 it is under "Show more options".'
