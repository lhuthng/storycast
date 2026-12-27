# Install bm for the join token's release and join the conductor as a worker.
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$Token,
    [string]$Name = $env:COMPUTERNAME,
    [switch]$WithMix,
    [switch]$Service,
    [string]$Root = $(if ($env:BM_ROOT) { $env:BM_ROOT } else { Join-Path $env:USERPROFILE ".bm-worker" })
)

$ErrorActionPreference = "Stop"

function Get-Base64UrlJson([string]$value) {
    $body = $value.Replace('-', '+').Replace('_', '/')
    while ($body.Length % 4 -ne 0) { $body += '=' }
    $bytes = [Convert]::FromBase64String($body)
    return [Text.Encoding]::UTF8.GetString($bytes) | ConvertFrom-Json
}

$info = Get-Base64UrlJson $Token
$tag = if ($info.tag) { [string]$info.tag } else { "latest" }
$repo = if ($info.repo) { [string]$info.repo } else { "lhuthng/storycast" }
if ($tag -eq "latest") {
    $base = "https://github.com/$repo/releases/latest/download"
} else {
    $base = "https://github.com/$repo/releases/download/$tag"
}

$asset = "bm-windows-x86_64.zip"
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("bm-install-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $tmp | Out-Null

try {
    Write-Host "downloading $asset from $repo ($tag)"
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile (Join-Path $tmp $asset)
    Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile (Join-Path $tmp "SHA256SUMS")

    $got = (Get-FileHash -Algorithm SHA256 (Join-Path $tmp $asset)).Hash.ToLowerInvariant()
    $want = $null
    foreach ($line in Get-Content (Join-Path $tmp "SHA256SUMS")) {
        $parts = $line.Trim() -split '\s+', 2
        if ($parts.Length -eq 2) {
            $file = $parts[1].TrimStart('*')
            if ($file -eq $asset) { $want = $parts[0].ToLowerInvariant(); break }
        }
    }
    if (-not $want) { throw "SHA256SUMS has no entry for $asset" }
    if ($got -ne $want) { throw "checksum mismatch for ${asset}: got $got, want $want" }

    Expand-Archive -Path (Join-Path $tmp $asset) -DestinationPath $tmp -Force
    $exe = Get-ChildItem -Path $tmp -Recurse -Filter "bm.exe" | Select-Object -First 1
    if (-not $exe) { throw "$asset does not hold bm.exe" }

    $binDir = Join-Path $env:USERPROFILE "bin"
    New-Item -ItemType Directory -Path $binDir -Force | Out-Null
    $bm = Join-Path $binDir "bm.exe"
    Copy-Item -Path $exe.FullName -Destination $bm -Force

    $userPath = [Environment]::GetEnvironmentVariable("Path", "User")
    if (-not ($userPath -split ';' | Where-Object { $_ -eq $binDir })) {
        $newPath = if ($userPath) { "$userPath;$binDir" } else { $binDir }
        [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
    }
    $env:Path = "$binDir;$env:Path"
    Write-Host "installed bm at $bm"
} finally {
    Remove-Item -Path $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

if ($WithMix) {
    $missing = @()
    if (-not (Get-Command ffmpeg -ErrorAction SilentlyContinue)) { $missing += "Gyan.FFmpeg" }
    if (-not (Get-Command sox -ErrorAction SilentlyContinue)) { $missing += "ChrisBagwell.SoX" }
    if ($missing.Count -gt 0) {
        if (Get-Command winget -ErrorAction SilentlyContinue) {
            foreach ($id in $missing) {
                winget install --id $id -e --accept-source-agreements --accept-package-agreements
            }
        } else {
            Write-Warning "winget is missing; install ffmpeg and sox by hand"
        }
    }
}

New-Item -ItemType Directory -Path $Root -Force | Out-Null
$joinArgs = @("--root", $Root, "worker", "join", $Token, "--name", $Name)

if ($Service) {
    $action = New-ScheduledTaskAction -Execute $bm -Argument ($joinArgs -join ' ')
    $trigger = New-ScheduledTaskTrigger -AtLogOn
    Register-ScheduledTask -TaskName "storycast-bm-worker" -Action $action -Trigger $trigger -Force | Out-Null
    Start-ScheduledTask -TaskName "storycast-bm-worker"
    Write-Host "installed Scheduled Task storycast-bm-worker"
    exit 0
}

Write-Host "joining conductor as $Name"
& $bm @joinArgs
exit $LASTEXITCODE
