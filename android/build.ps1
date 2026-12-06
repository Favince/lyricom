<#
.SYNOPSIS
    Builds android/build/lyricom.apk without Gradle: cargo-ndk, javac, d8, aapt2, zipalign, apksigner.
.EXAMPLE
    ./android/build.ps1                    # phones (arm64-v8a) + emulator (x86_64)
    ./android/build.ps1 -Abi x86_64        # emulator only, faster
    ./android/build.ps1 -Install           # also install on the connected device / emulator
#>
param(
    [string[]]$Abi = @("arm64-v8a", "x86_64"),
    [switch]$Install,
    [switch]$Debug
)
$ErrorActionPreference = "Stop"
$here = $PSScriptRoot
$root = Split-Path $here -Parent
$out = Join-Path $here "build"
$minSdk = 26
$targetSdk = 35

$sdk = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { Join-Path $env:LOCALAPPDATA "Android\Sdk" }
if (-not (Test-Path $sdk)) { throw "Android SDK not found. Set ANDROID_HOME." }
$ndk = if ($env:ANDROID_NDK_HOME) { $env:ANDROID_NDK_HOME } else {
    Get-ChildItem (Join-Path $sdk "ndk") -Directory | Where-Object { Test-Path (Join-Path $_.FullName "source.properties") } |
        Sort-Object { [version]$_.Name } | Select-Object -Last 1 -ExpandProperty FullName
}
if (-not $ndk) { throw "Android NDK not found. Install it with: sdkmanager `"ndk;29.0.14206865`"" }
$bt = Get-ChildItem (Join-Path $sdk "build-tools") -Directory | Sort-Object { [version]$_.Name } | Select-Object -Last 1 -ExpandProperty FullName
$jar = Get-ChildItem (Join-Path $sdk "platforms") -Directory | Sort-Object { [int]($_.Name -replace '\D', '') } |
    Select-Object -Last 1 | ForEach-Object { Join-Path $_.FullName "android.jar" }
$env:ANDROID_HOME = $sdk
$env:ANDROID_NDK_HOME = $ndk

function Step($name) { Write-Host "==> $name" -ForegroundColor Cyan }
function Run($exe, [string[]]$argv) {
    # tools write progress to stderr; Windows PowerShell would turn that into errors under "Stop"
    $old = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try { & $exe @argv 2>&1 | ForEach-Object { "$_" } }
    finally { $ErrorActionPreference = $old }
    if ($LASTEXITCODE -ne 0) { throw "$exe failed with exit code $LASTEXITCODE" }
}

Remove-Item $out -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $out | Out-Null

Step "Rust ($($Abi -join ', '))"
$targets = $Abi | ForEach-Object { "-t"; $_ }
$cargoProfile = if ($Debug) { @() } else { @("--release") }
Push-Location $root
try { Run cargo (@("ndk") + $targets + @("-P", "$minSdk", "-o", (Join-Path $out "lib"), "build") + $cargoProfile + @("-p", "lyricom-android")) }
finally { Pop-Location }

Step "Java"
$classes = Join-Path $out "classes"
New-Item -ItemType Directory -Force $classes | Out-Null
$java = Get-ChildItem (Join-Path $here "java") -Recurse -Filter *.java | ForEach-Object { $_.FullName }
Run javac (@("--release", "11", "-nowarn", "-classpath", $jar, "-d", $classes) + $java)
$classFiles = Get-ChildItem $classes -Recurse -Filter *.class | ForEach-Object { $_.FullName }
Run (Join-Path $bt "d8.bat") (@("--release", "--min-api", "$minSdk", "--lib", $jar, "--output", $out) + $classFiles)

Step "Resources"
$res = Join-Path $out "res"
foreach ($d in @{ "mdpi" = 48; "hdpi" = 64; "xhdpi" = 128; "xxhdpi" = 256; "xxxhdpi" = 512 }.GetEnumerator()) {
    $dir = Join-Path $res "mipmap-$($d.Key)"
    New-Item -ItemType Directory -Force $dir | Out-Null
    Copy-Item (Join-Path $root "assets\icon\lyricom-$($d.Value).png") (Join-Path $dir "ic_launcher.png")
}
$aapt2 = Join-Path $bt "aapt2.exe"
Run $aapt2 @("compile", "--dir", $res, "-o", (Join-Path $out "res.zip"))
$base = Join-Path $out "base.apk"
Run $aapt2 @("link", "-o", $base, "--manifest", (Join-Path $here "AndroidManifest.xml"), "-I", $jar,
    "--min-sdk-version", "$minSdk", "--target-sdk-version", "$targetSdk", (Join-Path $out "res.zip"))

Step "Package"
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$zip = [System.IO.Compression.ZipFile]::Open($base, "Update")
try {
    [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, (Join-Path $out "classes.dex"), "classes.dex") | Out-Null
    foreach ($a in $Abi) {
        Get-ChildItem (Join-Path $out "lib\$a") -Filter *.so | ForEach-Object {
            [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $_.FullName, "lib/$a/$($_.Name)") | Out-Null
        }
    }
} finally { $zip.Dispose() }
$aligned = Join-Path $out "aligned.apk"
Run (Join-Path $bt "zipalign.exe") @("-P", "16", "-f", "4", $base, $aligned)

Step "Sign"
$ks = Join-Path $here "debug.keystore"
if (-not (Test-Path $ks)) {
    Run keytool @("-genkeypair", "-keystore", $ks, "-storepass", "android", "-keypass", "android", "-alias", "lyricom",
        "-keyalg", "RSA", "-keysize", "2048", "-validity", "10000", "-dname", "CN=Lyricom Debug")
}
$apk = Join-Path $out "lyricom.apk"
Run (Join-Path $bt "apksigner.bat") @("sign", "--ks", $ks, "--ks-pass", "pass:android", "--key-pass", "pass:android", "--out", $apk, $aligned)
Write-Host "APK: $apk ($([math]::Round((Get-Item $apk).Length / 1MB, 1)) MB)" -ForegroundColor Green

if ($Install) {
    Step "Install"
    $adb = Join-Path $sdk "platform-tools\adb.exe"
    Run $adb @("install", "-r", $apk)
    Run $adb @("shell", "am", "start", "-n", "app.lyricom/.LyricomActivity")
}
