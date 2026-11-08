# Fetches the Windows SDL binary that tools/sdl.toml pins, verifies its SHA-256, and makes it
# available to the build (LIB, for SDL3.lib) and to the tests (PATH, for SDL3.dll).
# Used by the Windows CI job. Usage: pwsh tools/fetch-sdl.ps1
$ErrorActionPreference = 'Stop'
$toml = Get-Content (Join-Path $PSScriptRoot 'sdl.toml') -Raw
$section = ($toml -split '\[windows\]')[1] -split '\n\[' | Select-Object -First 1
$url = [regex]::Match($section, 'url\s*=\s*"([^"]+)"').Groups[1].Value
$sha = [regex]::Match($section, 'sha256\s*=\s*"([0-9a-f]{64})"').Groups[1].Value
$version = [regex]::Match($toml, '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
if (-not $url -or -not $sha -or -not $version) { throw 'tools/sdl.toml lacks the Windows url, sha256, or version' }

$dir = Join-Path $env:RUNNER_TEMP 'sdl'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$zip = Join-Path $dir 'sdl.zip'
# GitHub's release downloads sometimes time out; retry with backoff before failing the job.
for ($try = 1; ; $try++) {
    try {
        Invoke-WebRequest -Uri $url -OutFile $zip
        break
    } catch {
        if ($try -ge 4) { throw }
        Write-Warning "SDL download failed (try $try of 4): $($_.Exception.Message)"
        Start-Sleep -Seconds ([math]::Pow(2, $try) * 5)
    }
}
$actual = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLower()
if ($actual -ne $sha) { throw "SDL package hash $actual doesn't match tools/sdl.toml ($sha)" }
Expand-Archive -Path $zip -DestinationPath $dir -Force
$lib = Join-Path $dir "SDL3-$version\lib\x64"
if (-not (Test-Path (Join-Path $lib 'SDL3.dll'))) { throw "no SDL3.dll in $lib" }
"LIB=$lib;$env:LIB" | Out-File -FilePath $env:GITHUB_ENV -Append -Encoding utf8
$lib | Out-File -FilePath $env:GITHUB_PATH -Append -Encoding utf8
Write-Output "SDL $version from $url, verified, in $lib"
