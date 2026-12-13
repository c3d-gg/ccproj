"""Fake Claude Code history for screenshots: project folders + ~/.claude/projects-style chats.

    python scripts/demo-data.py <root>

<root> should be a short path (e.g. a `subst` drive like Q:\\) since paths show in the UI.
Creates <root>\\dev\\..., <root>\\work\\... and <root>\\.claude\\projects\\...
Then: CLAUDE_CONFIG_DIR=<root>\\.claude ccproj ls
"""

import json
import os
import sys
import uuid
from datetime import datetime, timedelta, timezone

root = sys.argv[1].rstrip("\\/") + "\\"
now = datetime.now(timezone.utc)
ago = lambda **kw: now - timedelta(**kw)

# folder -> marker file
FOLDERS = {
    r"dev\ccproj": "Cargo.toml",
    r"dev\pixel-garden": "project.godot",
    r"dev\orbit-idle": "package.json",
    r"dev\weather-bot": "package.json",
    r"dev\synth-notes": "Cargo.toml",
    r"dev\dotfiles": ".git",
    r"dev\tile-forge": "Cargo.toml",
    r"dev\dungeon-gen": "Cargo.toml",
    r"dev\shader-sandbox": "package.json",
    r"dev\tiny-tower": "project.godot",
    r"dev\recipe-api": "go.mod",
    r"work\api-gateway": "go.mod",
    r"work\billing-ui": "package.json",
    r"work\infra": ".git",
}

# (cwd, branch, ai title, first prompt, last prompt, last active, started, {subfolder: mentions})
CHATS = [
    (r"dev\ccproj", "main", "Hotkey launcher for Claude chats",
     "a hotkey window that lists my claude projects and resumes a chat?", "ctrl+a in the search bar please",
     ago(minutes=4), ago(hours=3), {}),
    (r"dev\ccproj", "main", "Nested project detection",
     "show the projects inside dev when I search", "only count folders with 3+ projects",
     ago(days=1), ago(days=1, hours=2), {}),
    (r"dev", "", "Scaffold tile-forge renderer",
     "start a wgpu renderer for the tile-forge map editor", "add chunked redraws next",
     ago(minutes=25), ago(hours=2), {"tile-forge": 14}),
    (r"dev", "", "Compare save formats across games",
     "which of my idle games has the cleanest save format?", "port orbit-idle's migration helper",
     ago(days=2), ago(days=2, hours=1), {"orbit-idle": 9, "pixel-garden": 5}),
    (r"dev", "", "Clean up old prototypes",
     "what in dev hasn't been touched in months?", "archive dungeon-gen, keep the noise module",
     ago(days=9), ago(days=9, hours=1), {"dungeon-gen": 6}),
    (r"dev\pixel-garden", "main", "Crop growth timers",
     "crops should keep growing while the game is closed", "show a sparkle when one is ready",
     ago(hours=2), ago(hours=5), {}),
    (r"dev\pixel-garden", "autotile", "Tilemap autotiling rules",
     "set up terrain autotiling for the paths", "fix the diagonal corners",
     ago(days=3), ago(days=3, hours=2), {}),
    (r"dev\orbit-idle", "main", "Prestige curve tuning",
     "first prestige comes too early, can we flatten the curve?", "graph it against the old one",
     ago(days=1, hours=3), ago(days=1, hours=5), {}),
    (r"dev\orbit-idle", "offline", "Offline progress catch-up",
     "simulate offline gains without freezing on load", "cap at 12 hours",
     ago(days=4), ago(days=4, hours=1), {}),
    (r"dev\orbit-idle", "main", "Save migration v3",
     "migrate saves from v2 without losing upgrades", "add a test with an old save",
     ago(weeks=2), ago(weeks=2, hours=1), {}),
    (r"dev\weather-bot", "main", "Forecast slash command",
     "add /forecast <city> to the discord bot", "cache results for 10 minutes",
     ago(hours=6), ago(hours=7), {}),
    (r"dev\synth-notes", "main", "MIDI input latency",
     "notes lag behind the keyboard by ~40ms", "try a smaller audio buffer",
     ago(days=5), ago(days=5, hours=1), {}),
    (r"dev\dotfiles", "main", "PowerShell prompt theme",
     "make my prompt show the git branch and last exit code", "shorter path segment",
     ago(weeks=3), ago(weeks=3, hours=1), {}),
    (r"work\api-gateway", "feat/rate-limit", "Rate limiter middleware",
     "token bucket rate limiting per API key", "make the limits configurable per route",
     ago(days=1), ago(days=1, hours=4), {}),
    (r"work\billing-ui", "main", "Invoice table pagination",
     "the invoices table freezes with 5k rows", "virtualize it",
     ago(days=6), ago(days=6, hours=1), {}),
]


def iso(t):
    return t.strftime("%Y-%m-%dT%H:%M:%S.") + f"{t.microsecond // 1000:03d}Z"


for rel, marker in FOLDERS.items():
    d = os.path.join(root, rel)
    os.makedirs(d, exist_ok=True)
    m = os.path.join(d, marker)
    if marker == ".git":
        os.makedirs(m, exist_ok=True)
    elif not os.path.exists(m):
        open(m, "w").close()

projects = os.path.join(root, ".claude", "projects")
for cwd_rel, branch, title, first, last, last_t, start_t, mentions in CHATS:
    cwd = os.path.join(root, cwd_rel)
    key = cwd.replace(":", "-").replace("\\", "-")
    sid = str(uuid.uuid4())
    base = {"cwd": cwd, "gitBranch": branch, "sessionId": sid, "isSidechain": False}
    lines = [
        {**base, "type": "user", "timestamp": iso(start_t), "message": {"role": "user", "content": first}},
        {**base, "type": "assistant", "timestamp": iso(start_t + timedelta(minutes=1)),
         "message": {"role": "assistant", "content": [{"type": "text", "text": "On it."}]}},
    ]
    for sub, n in mentions.items():
        for i in range(n):
            path = os.path.join(cwd, sub, "src", f"file{i}.rs")
            lines.append({**base, "type": "assistant", "timestamp": iso(start_t + timedelta(minutes=2 + i)),
                          "message": {"role": "assistant", "content": [
                              {"type": "tool_use", "name": "Read", "input": {"file_path": path}}]}})
    lines += [
        {"type": "ai-title", "aiTitle": title, "sessionId": sid},
        {**base, "type": "user", "timestamp": iso(last_t), "message": {"role": "user", "content": last}},
        {"type": "last-prompt", "lastPrompt": last, "sessionId": sid},
    ]
    os.makedirs(os.path.join(projects, key), exist_ok=True)
    f = os.path.join(projects, key, sid + ".jsonl")
    with open(f, "w", encoding="utf-8") as out:
        for line in lines:
            out.write(json.dumps(line) + "\n")
    os.utime(f, (last_t.timestamp(), last_t.timestamp()))

print(f"demo data in {root}  (CLAUDE_CONFIG_DIR={os.path.join(root, '.claude')})")
