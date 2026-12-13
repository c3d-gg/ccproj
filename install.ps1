# Build and install ccproj (CLI) + ccproj-gui (hotkey launcher). Windows only.
#   ./install.ps1              build, copy to ~/.local/bin, hook `cc` into $PROFILE, start gui at login
#   ./install.ps1 -NoStartup   skip the login shortcut
#   ./install.ps1 -Uninstall   undo all of the above
param([switch]$NoStartup, [switch]$Uninstall)
$ErrorActionPreference = 'Stop'

$repo    = $PSScriptRoot
$bin     = Join-Path $HOME '.local\bin'
$hook    = ". `"$repo\shell\cc.ps1`""
$startup = Join-Path ([Environment]::GetFolderPath('Startup')) 'ccproj-gui.lnk'

Get-Process ccproj-gui -ErrorAction SilentlyContinue | Stop-Process -Force

if ($Uninstall) {
    Remove-Item "$bin\ccproj.exe", "$bin\ccproj-gui.exe", $startup -ErrorAction SilentlyContinue
    if (Test-Path $PROFILE) {
        (Get-Content $PROFILE) | Where-Object { $_ -ne $hook -and $_ -ne '# ccproj: `cc` project picker' } | Set-Content $PROFILE
    }
    Remove-Item (Join-Path $env:LOCALAPPDATA 'ccproj') -Recurse -ErrorAction SilentlyContinue
    'uninstalled'
    return
}

Push-Location $repo
try { cargo build --release; if ($LASTEXITCODE) { throw 'cargo build failed' } } finally { Pop-Location }

New-Item -ItemType Directory -Force $bin | Out-Null
Copy-Item "$repo\target\release\ccproj.exe", "$repo\target\release\ccproj-gui.exe" $bin -Force
"installed ccproj.exe, ccproj-gui.exe -> $bin"
if (-not (($env:PATH -split ';') -contains $bin)) { "warning: $bin is not on PATH" }

if (-not (Test-Path $PROFILE)) { New-Item -ItemType File -Force $PROFILE | Out-Null }
if (-not (Select-String -LiteralPath $PROFILE -SimpleMatch $hook -Quiet)) {
    Add-Content $PROFILE "`n# ccproj: ``cc`` project picker`n$hook"
    "added cc to $PROFILE (open a new shell, or: . `$PROFILE)"
}

if (-not $NoStartup) {
    $sh = (New-Object -ComObject WScript.Shell).CreateShortcut($startup)
    $sh.TargetPath = "$bin\ccproj-gui.exe"
    $sh.Arguments = '--background'
    $sh.Description = 'Claude project launcher (ctrl+alt+c)'
    $sh.Save()
    "login shortcut: $startup"
}

Start-Process "$bin\ccproj-gui.exe" -ArgumentList '--background'
'ccproj-gui running: press ctrl+alt+c'
