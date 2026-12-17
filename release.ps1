# Usage: .\release.ps1 -Version 1.2.0 -Notes "What changed"
param([Parameter(Mandatory)][string]$Version, [string]$Notes = "Improvements and fixes")
$ErrorActionPreference = "Stop"
$repo = "Amincherradi/meeting-ai-desktop"
$env:Path += ";$env:USERPROFILE\.cargo\bin"
$env:TAURI_SIGNING_PRIVATE_KEY = "$env:USERPROFILE\.tauri\meeting-ai.key"
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""

# 1. bump version
(Get-Content src-tauri\tauri.conf.json -Raw) -replace '"version": "[\d\.]+"', "`"version`": `"$Version`"" | Set-Content src-tauri\tauri.conf.json -NoNewline
(Get-Content src-tauri\Cargo.toml -Raw) -replace '(?m)^version = "[\d\.]+"', "version = `"$Version`"" | Set-Content src-tauri\Cargo.toml -NoNewline

# 2. build + sign
npx tauri build
$b = "src-tauri\target\release\bundle\nsis"
$exe = "$b\Meeting-AI_${Version}_x64-setup.exe"
Copy-Item "$b\Meeting AI_${Version}_x64-setup.exe" $exe -Force
$sig = (Get-Content "$b\Meeting AI_${Version}_x64-setup.exe.sig" -Raw).Trim()

# 3. latest.json
@{ version = $Version; notes = $Notes; pub_date = (Get-Date).ToUniversalTime().ToString("o")
   platforms = @{ "windows-x86_64" = @{ signature = $sig
     url = "https://github.com/$repo/releases/download/v$Version/Meeting-AI_${Version}_x64-setup.exe" } } } |
  ConvertTo-Json -Depth 5 | Set-Content "$b\latest.json"

# 4. commit, push, publish
git add -A; git commit -m "Release $Version`n`nCo-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"; git push
gh release create "v$Version" $exe "$b\latest.json" --repo $repo --title "Meeting AI $Version" --notes $Notes
gh release upload updates "$b\latest.json" --repo $repo --clobber
Write-Host "Released $Version. Installed apps will offer it on next launch."
