# Builds the card driver into target\driver. Changes nothing outside the repository.
# Needs Visual Studio Build Tools, a Windows SDK, and the WDK package unpacked in
# target\downloads\wdk (NuGet: Microsoft.Windows.WDK.x64 10.0.26100.6584).
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$wdk = Join-Path $root 'target\downloads\wdk\c'
$out = Join-Path $root 'target\driver'
$vcvars = Get-ChildItem "${env:ProgramFiles(x86)}\Microsoft Visual Studio\*\*\VC\Auxiliary\Build\vcvars64.bat",
    "$env:ProgramFiles\Microsoft Visual Studio\*\*\VC\Auxiliary\Build\vcvars64.bat" -ErrorAction SilentlyContinue |
    Select-Object -Last 1 -ExpandProperty FullName
if (-not $vcvars) { throw 'Visual Studio C++ tools were not found.' }
if (-not (Test-Path "$wdk\Include\wdf\umdf\2.31\wdf.h")) { throw "The driver headers are missing from $wdk" }
New-Item $out -ItemType Directory -Force | Out-Null

$defines = '/D_AMD64_ /DAMD64 /D_WIN64 /DUNICODE /D_UNICODE /D_WIN32_WINNT=0x0A00 /DUMDF_VERSION_MAJOR=2 /DUMDF_VERSION_MINOR=31 /DUMDF_USING_NTSTATUS'
$compile = "cl /nologo /LD /O2 /W4 /WX /GS /guard:cf /MT $defines " +
    "/external:W0 /external:I`"$wdk\Include\wdf\umdf\2.31`" /Fo`"$out\\`" /Fe`"$out\mdrop_card.dll`" `"$PSScriptRoot\mdrop_card.c`" " +
    "/link /guard:cf /DYNAMICBASE /NXCOMPAT `"$wdk\Lib\wdf\umdf\x64\2.31\WdfDriverStubUm.lib`" ntdll.lib kernel32.lib"
$batch = Join-Path $out 'build.cmd'
Set-Content $batch "@set VSCMD_SKIP_SENDTELEMETRY=1`r`n@call `"$vcvars`" >nul 2>nul`r`n@$compile" -Encoding ascii
& cmd /c $batch
if ($LASTEXITCODE) { throw 'The driver did not compile.' }

$package = Join-Path $out 'package'
New-Item $package -ItemType Directory -Force | Out-Null
Copy-Item "$PSScriptRoot\mdrop_card.inf", "$out\mdrop_card.dll" $package -Force
& "$wdk\tools\10.0.26100.0\x64\infverif.exe" /v /w "$package\mdrop_card.inf"
if ($LASTEXITCODE) { throw 'The INF file has errors.' }
& "$wdk\bin\10.0.26100.0\x86\Inf2Cat.exe" "/driver:$package" /os:10_CO_X64 /verbose
if ($LASTEXITCODE) { throw 'The catalog could not be made.' }
Get-ChildItem $package | Select-Object Name, Length
