# Stellt target\windows-app zusammen: lz-vision-mixer.exe mit GStreamer (offizielle MSVC-Laufzeit, ohne
# GPL-Teile) und dem Starter „LZ Vision Mixer.exe“ (Infobereich, keine Konsole).
#   packaging\windows-bundle.ps1 -GstRoot "C:\Program Files\gstreamer\1.0\msvc_x86_64"
param([Parameter(Mandatory = $true)][string]$GstRoot)
$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)

$app = "target\windows-app"
if (Test-Path $app) { Remove-Item -Recurse -Force $app }
$bin = New-Item -ItemType Directory "$app\bin"
$plugins = New-Item -ItemType Directory "$app\lib\gstreamer-1.0"
New-Item -ItemType Directory "$app\lib\gio\modules", "$app\libexec\gstreamer-1.0", "$app\etc\ssl\certs" | Out-Null

# GPL-Bibliotheken, die nie mitkommen (die zugehörigen Plugins fliegen unten über ihre Lizenz raus)
# Regex auf den Dateinamen; „dca“ nur am Wortanfang, sonst träfe es gstclosedcaption.dll
$gplPattern = '(^|[^a-z])(lib|gst)?(x264|x265|a52|dca|dtsdec|resindvd|dvdread|dvdnav|mpeg2|fdk)'
function Test-Gpl($name) { return $name.ToLower() -match $gplPattern }

# Engine dieses Repos
Copy-Item engine\target\release\lz-vision-mixer.exe $bin
Copy-Item LICENSE "$app\LICENSE.txt"
Copy-Item packaging\WINDOWS-README.txt "$app\README.txt"

# GStreamer-Laufzeit
Get-ChildItem "$GstRoot\bin\*.dll" | Where-Object { -not (Test-Gpl $_.Name) } | Copy-Item -Destination $bin
Copy-Item "$GstRoot\libexec\gstreamer-1.0\gst-plugin-scanner.exe" "$app\libexec\gstreamer-1.0\"
Copy-Item "$GstRoot\lib\gio\modules\*.dll" "$app\lib\gio\modules\" -ErrorAction SilentlyContinue
Copy-Item "$GstRoot\etc\ssl\certs\ca-certificates.crt" "$app\etc\ssl\certs\"

# Lizenztexte der mitgelieferten Bestandteile (ohne die weggelassenen GPL-Teile)
$skip = 'a52dec', 'libdca', 'libdvdnav', 'libdvdread', 'x264', 'x265', 'x265-src', 'gst-python-1.0', 'pycairo', 'pygobject', 'gst-devtools-1.0', 'gst-editing-services-1.0', 'gst-shell', 'dump-versions', 'pkg-config', 'gobject-introspection'
New-Item -ItemType Directory "$app\share\licenses" | Out-Null
Get-ChildItem "$GstRoot\share\licenses" -ErrorAction SilentlyContinue | Where-Object { $skip -notcontains $_.Name } | Copy-Item -Recurse -Destination "$app\share\licenses"

$inspect = "$GstRoot\bin\gst-inspect-1.0.exe"
$removed = @()
foreach ($p in Get-ChildItem "$GstRoot\lib\gstreamer-1.0\*.dll") {
  if ($p.Name -like '*python*') { continue }
  $env:GST_REGISTRY_1_0 = "$env:RUNNER_TEMP\inspect-registry.bin"
  $lic = (& $inspect $p.FullName 2>$null | Select-String -Pattern '^\s+License\s+(\S+)' | Select-Object -First 1)
  if (-not $lic) { throw "Lizenz von $($p.Name) unbekannt" }
  $license = $lic.Matches[0].Groups[1].Value
  if ($license -eq 'GPL') { $removed += $p.Name; continue }
  Copy-Item $p.FullName $plugins
}
Write-Host "GPL-Plugins entfernt: $($removed -join ', ')"

# Starter mit Symbol im Infobereich (.NET Framework 4.x ist Teil von Windows 10/11)
$csc = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
& $csc /nologo /target:winexe /optimize+ /win32icon:packaging\icon\lz-vision-mixer.ico `
  /r:System.Windows.Forms.dll /r:System.Drawing.dll "/out:$app\LZ Vision Mixer.exe" packaging\windows\Launcher.cs
if ($LASTEXITCODE -ne 0) { throw "Starter ließ sich nicht bauen" }

# Prüfung wie auf einem frischen Rechner: PATH ohne GStreamer, jedes Plugin lädt aus dem Bündel
$clean = "$env:WINDIR\System32;$env:WINDIR"
Copy-Item $inspect "$bin\gst-inspect-check.exe"
$env:GST_PLUGIN_SYSTEM_PATH_1_0 = (Resolve-Path $plugins).Path
$env:GST_PLUGIN_SCANNER_1_0 = (Resolve-Path "$app\libexec\gstreamer-1.0\gst-plugin-scanner.exe").Path
$env:GST_REGISTRY_1_0 = "$env:RUNNER_TEMP\check-registry.bin"
$oldPath = $env:PATH; $env:PATH = $clean
$black = & "$bin\gst-inspect-check.exe" -b 2>$null | Where-Object { $_ -and $_ -notmatch '^Total|Blacklisted' }
$env:PATH = $oldPath
Remove-Item "$bin\gst-inspect-check.exe", $env:GST_REGISTRY_1_0 -ErrorAction SilentlyContinue
Remove-Item Env:GST_PLUGIN_SYSTEM_PATH_1_0, Env:GST_PLUGIN_SCANNER_1_0, Env:GST_REGISTRY_1_0
if ($black) { throw "Plugins laden nicht aus dem Bündel: $black" }
foreach ($f in Get-ChildItem -Recurse $app -Include *.dll, *.exe) { if (Test-Gpl $f.Name) { throw "GPL-Datei im Bündel: $($f.Name)" } }

$env:PATH = $clean
& "$bin\lz-vision-mixer.exe" --version
if ($LASTEXITCODE -ne 0) { $env:PATH = $oldPath; throw "lz-vision-mixer.exe startet nicht" }
# Engine kurz starten und die Fähigkeiten aus /api/state lesen
$engine = Start-Process "$bin\lz-vision-mixer.exe" -ArgumentList "--no-config", "--listen", "127.0.0.1:4295", "--osc", "off" -PassThru -NoNewWindow `
  -RedirectStandardError "$env:RUNNER_TEMP\engine-err.log" -RedirectStandardOutput "$env:RUNNER_TEMP\engine-out.log"
$env:PATH = $oldPath
$state = $null
for ($i = 0; $i -lt 60 -and -not $state; $i++) {
  Start-Sleep -Milliseconds 500
  try { $state = Invoke-RestMethod http://127.0.0.1:4295/api/state } catch { if ($engine.HasExited) { break } }
}
Stop-Process -Id $engine.Id -Force -ErrorAction SilentlyContinue
if (-not $state) { Get-Content "$env:RUNNER_TEMP\engine-err.log" -ErrorAction SilentlyContinue; throw "Engine startet nicht aus dem Bündel" }
$caps = $state.capabilities
Write-Host "Encoder: $($caps.encoders -join ', ') · NDI $($caps.ndi) · DeckLink $($caps.decklink) · SRT $($caps.srt)"
# mfh264enc fehlt auf Windows Server ohne Media Foundation, deshalb nicht Pflicht
foreach ($need in 'openh264enc', 'avenc_aac') { if ($caps.encoders -notcontains $need) { throw "$need fehlt im Bündel" } }
if (-not ($caps.srt -and $caps.decklink)) { throw "SRT oder DeckLink fehlt im Bündel" }
# ndisrc meldet sich erst mit installierter NDI-Runtime an; hier zählt, dass das Plugin im Bündel liegt
if (-not (Test-Path "$plugins\gstndi.dll")) { throw "NDI-Plugin fehlt im Bündel" }
$size = (Get-ChildItem -Recurse $app | Measure-Object -Sum Length).Sum / 1MB
Write-Host ("Windows-Bündel: {0:N0} MB" -f $size)
