# Install the RustLobby native messaging host for Chromium and Firefox on Windows.
$ErrorActionPreference = "Stop"
$Dir = Split-Path -Parent $MyInvocation.MyCommand.Path
$HostExe = Join-Path $Dir "rustlobby-native-host.exe"
if (!(Test-Path $HostExe)) {
    Write-Error "Missing executable: $HostExe"
    exit 1
}
$HostPath = ($HostExe -replace '\\', '\\')
$ChromeJson = Join-Path $Dir "com.rustlobby.bridge.chromium.json"
$FirefoxJson = Join-Path $Dir "com.rustlobby.bridge.firefox.json"
(Get-Content (Join-Path $Dir "com.rustlobby.bridge.chromium.template.json") -Raw).Replace("__NATIVE_HOST_PATH__", $HostPath) | Set-Content -Encoding UTF8 $ChromeJson
(Get-Content (Join-Path $Dir "com.rustlobby.bridge.firefox.template.json") -Raw).Replace("__NATIVE_HOST_PATH__", $HostPath) | Set-Content -Encoding UTF8 $FirefoxJson
$ChromeKey = "HKCU:\Software\Google\Chrome\NativeMessagingHosts\com.rustlobby.bridge"
New-Item -Path $ChromeKey -Force | Out-Null
New-ItemProperty -Path $ChromeKey -Name "(Default)" -Value $ChromeJson -PropertyType String -Force | Out-Null
$ChromiumKey = "HKCU:\Software\Chromium\NativeMessagingHosts\com.rustlobby.bridge"
New-Item -Path $ChromiumKey -Force | Out-Null
New-ItemProperty -Path $ChromiumKey -Name "(Default)" -Value $ChromeJson -PropertyType String -Force | Out-Null
$FirefoxKey = "HKCU:\Software\Mozilla\NativeMessagingHosts\com.rustlobby.bridge"
New-Item -Path $FirefoxKey -Force | Out-Null
New-ItemProperty -Path $FirefoxKey -Name "(Default)" -Value $FirefoxJson -PropertyType String -Force | Out-Null
Write-Host "Installed RustLobby native host for Chrome/Chromium/Firefox (current user)."
Write-Host "Reload the browser extension and refresh the RustLobby web app."
