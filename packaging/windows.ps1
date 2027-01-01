# Packages the release build as an installer: packaging/windows.ps1 [output directory]
param([string]$Output = "dist")

$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
Set-Location (Join-Path $PSScriptRoot "..")
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
$Output = [IO.Path]::GetFullPath($Output, $PWD)

# Pinned, as it ends up in what users run.
$vulkanUrl = "https://sdk.lunarg.com/sdk/download/1.4.370.0/windows/vulkan-runtime-components.zip"
$vulkanSha256 = "c6da9e9a9cd77302e93fa4d1c5e1bbe7587abad80108d5dbebebe0d9ee9dd82f"

cargo build --release --locked --bin tuuwa

$work = Join-Path ([IO.Path]::GetTempPath()) "tuuwa-package"
Remove-Item $work -Recurse -Force -ErrorAction Ignore
$app = (New-Item -ItemType Directory (Join-Path $work "app")).FullName
Copy-Item LICENSE $app
foreach ($file in "tuuwa.exe", "onnxruntime.dll", "sherpa-onnx-c-api.dll") {
    Copy-Item (Join-Path $target "release/$file") $app
}

# Tuuwa does not start without the Vulkan loader, which only comes with graphics drivers.
$archive = Join-Path $work "vulkan.zip"
Invoke-WebRequest $vulkanUrl -OutFile $archive
if ((Get-FileHash $archive).Hash -ne $vulkanSha256) { throw "The Vulkan loader has the wrong checksum" }
Expand-Archive $archive $work
Copy-Item (Join-Path $work "VulkanRT-*/x64/vulkan-1.dll") $app
Copy-Item (Join-Path $work "VulkanRT-*/VulkanRT-License.txt") $app

# The C++ runtime is not part of Windows either.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$studio = & $vswhere -latest -products * -property installationPath
$runtime = Get-Item "$studio\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT" | Sort-Object FullName | Select-Object -Last 1
foreach ($file in "msvcp140.dll", "msvcp140_1.dll", "vcruntime140.dll", "vcruntime140_1.dll") {
    Copy-Item (Join-Path $runtime $file) $app
}

$version = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).packages[0].version
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Qp "/DVersion=$version" "/DSource=$app" "/DOutput=$Output" packaging\windows.iss
Write-Output (Join-Path $Output "Tuuwa-x86_64-setup.exe")
