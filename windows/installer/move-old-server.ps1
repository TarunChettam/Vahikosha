# Moves a Vahikosha server that was started by hand (the "Vahikosha Server" log-on task and its
# start script) into the Windows service the setup program installs. Run by VahikoshaSetup.exe,
# elevated and hidden, as the same Windows user who ran the old server.
#
# Safe by design:
#   * the old data folder is only COPIED, never changed or deleted (it stays as the backup);
#   * the database key is checked against the copied database before anything is switched;
#   * if any step fails, the old server is started again exactly as before.
#
# Exit codes: 0 moved, 10 nothing to move, 1 failed (old setup left running).

param(
    [Parameter(Mandatory = $true)][string]$ServerExe,
    [Parameter(Mandatory = $true)][string]$NewDataDir,
    [Parameter(Mandatory = $true)][string]$LogFile
)

$ErrorActionPreference = 'Stop'
$TaskName = 'Vahikosha Server'

function Log([string]$m) {
    $line = '{0}  {1}' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), $m
    Add-Content -LiteralPath $LogFile -Value $line -Encoding UTF8
}

function Find-OldSetup {
    $found = [ordered]@{ Task = $null; Script = $null; DataDir = $null; KeyFile = $null }
    $task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    if ($task) {
        $found.Task = $task
        foreach ($a in $task.Actions) {
            $text = "$($a.Execute) $($a.Arguments)"
            $m = [regex]::Match($text, '(?i)-File\s+"?([^"]+?\.ps1)"?(\s|$)')
            if ($m.Success) { $found.Script = $m.Groups[1].Value }
        }
    }
    $sources = @()
    if ($found.Script -and (Test-Path -LiteralPath $found.Script)) {
        $sources += (Get-Content -LiteralPath $found.Script -Raw)
    }
    foreach ($s in $sources) {
        $m = [regex]::Match($s, '(?i)--data-dir[''"\s]+([^''"\r\n]+?)[''"]?(\s|\r|\n|$)')
        if ($m.Success) { $found.DataDir = [Environment]::ExpandEnvironmentVariables($m.Groups[1].Value.Trim()) }
        $m = [regex]::Match($s, '(?i)VK_DB_KEY_FILE[''"]?\s*[=,]\s*[''"]([^''"]+)[''"]')
        if ($m.Success) { $found.KeyFile = [Environment]::ExpandEnvironmentVariables($m.Groups[1].Value.Trim()) }
    }
    if (-not $found.DataDir) {
        # The places the hand-made setup used, newest database first.
        $candidates = @(
            (Join-Path $env:LOCALAPPDATA 'Vahikosha-test\data'),
            (Join-Path $env:LOCALAPPDATA 'Packages\Claude_pzs8sxrjxfjjc\LocalCache\Local\Vahikosha-test\data')
        ) | Where-Object { Test-Path -LiteralPath (Join-Path $_ 'db\office.vkdb') }
        $found.DataDir = $candidates |
            Sort-Object { (Get-Item -LiteralPath (Join-Path $_ 'db\office.vkdb')).LastWriteTime } -Descending |
            Select-Object -First 1
    }
    if (-not $found.KeyFile -and $found.DataDir) {
        # make-key writes a plain key file; the hand-made setup kept it next to the data folder.
        $k = Join-Path (Split-Path -Parent $found.DataDir) 'db.key'
        if ((Test-Path -LiteralPath $k) -and -not (Test-Path -LiteralPath (Join-Path $found.DataDir 'keys\db.key'))) {
            $found.KeyFile = $k
        }
    }
    return $found
}

function Stop-OldServer {
    Get-Process -Name 'vahikosha-server' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and ($_.Path -ne $ServerExe) } |
        ForEach-Object { Log "stopping old server process $($_.Id) ($($_.Path))"; Stop-Process -Id $_.Id -Force }
    Start-Sleep -Seconds 2
}

function Start-OldServer($old) {
    if ($old.Task) {
        Log 'starting the old server again'
        Enable-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue | Out-Null
        Start-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    }
}

New-Item -ItemType Directory -Force -Path (Split-Path -Parent $LogFile) | Out-Null
Log "move-old-server: started as $env:USERNAME"
$old = Find-OldSetup
Log ("found: task={0} script={1} data={2} keyfile={3}" -f [bool]$old.Task, $old.Script, $old.DataDir, $old.KeyFile)
if (-not $old.DataDir -or -not (Test-Path -LiteralPath (Join-Path $old.DataDir 'db\office.vkdb'))) {
    Log 'no old server data found; nothing to move'
    exit 10
}
if (Test-Path -LiteralPath (Join-Path $NewDataDir 'db\office.vkdb')) {
    Log "the service already has data in $NewDataDir; not moving anything"
    exit 10
}

try {
    Stop-OldServer
    Log "copying $($old.DataDir) -> $NewDataDir"
    New-Item -ItemType Directory -Force -Path $NewDataDir | Out-Null
    # /E all folders, /COPY:DAT data+attributes+times (the new folder's permissions apply), /R:2 /W:2 short retries.
    & robocopy.exe $old.DataDir $NewDataDir /E /COPY:DAT /R:2 /W:2 /NP /NFL /NDL /XD logs | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "copy failed (robocopy code $LASTEXITCODE)" }

    $exportArgs = @('export-key', '--data-dir', $NewDataDir, '--out', $NewDataDir)
    if ($old.KeyFile) { $exportArgs += @('--key-file', $old.KeyFile) }
    Log "checking the database key against the copy"
    $out = & $ServerExe @exportArgs 2>&1
    Log ($out | Out-String).Trim()
    if ($LASTEXITCODE -ne 0) { throw 'the database key did not open the copied data' }

    if ($old.Task) {
        Disable-ScheduledTask -TaskName $TaskName | Out-Null
        Log "log-on task '$TaskName' switched off (kept, not deleted)"
    }
    Set-Content -LiteralPath (Join-Path $NewDataDir 'moved-from.txt') -Value $old.DataDir -Encoding UTF8
    Log 'moved'
    exit 0
}
catch {
    Log "FAILED: $($_.Exception.Message)"
    # Leave no half-moved copy behind for the service to pick up.
    foreach ($p in @('db', 'keys')) {
        $t = Join-Path $NewDataDir $p
        if (Test-Path -LiteralPath $t) {
            $aside = "$t.failed-move-$(Get-Date -Format 'yyyyMMdd-HHmmss')"
            Rename-Item -LiteralPath $t -NewName (Split-Path -Leaf $aside) -ErrorAction SilentlyContinue
        }
    }
    Start-OldServer $old
    exit 1
}
