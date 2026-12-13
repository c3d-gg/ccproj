# `cc` — Claude project picker. Dot-source from your PowerShell profile:
#   . "$HOME\Documents\dev\claude-projects\shell\cc.ps1"
#
#   cc               interactive picker (enter = resume latest chat, ^o = new WT tab)
#   cc orbit         picker pre-filtered
#   cc go orbit      straight into orbit-idle's latest chat (-N new chat, -c --continue, --cd)
#   cc open orbit    same, in a new Windows Terminal tab
#   cc ls / cc sessions <q> / cc find <text>
#
# ccproj.exe can't change this shell's directory itself, so it writes the command it wants
# run into $env:CCPROJ_EMIT and this function runs it (and adds it to history).
# Note: this shadows MinGW's cc.exe in interactive PowerShell only; builds are unaffected.

function cc {
    $emit = [System.IO.Path]::GetTempFileName()
    $line = $null
    try {
        $env:CCPROJ_EMIT = $emit
        & ccproj.exe @args
        $line = Get-Content -LiteralPath $emit -Raw -ErrorAction SilentlyContinue
    } finally {
        Remove-Item Env:\CCPROJ_EMIT -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $emit -ErrorAction SilentlyContinue
    }
    if ($line) {
        $line = $line.Trim()
        if (Get-Module PSReadLine) { [Microsoft.PowerShell.PSConsoleReadLine]::AddToHistory($line) }
        Write-Host "> $line" -ForegroundColor DarkGray
        Invoke-Expression $line
    }
}
