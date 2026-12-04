# Moves a Vahikosha server that was started by hand (the "Vahikosha Server" log-on task and its
# start script) into the Windows service the setup program installs. Run by VahikoshaSetup.exe,
# elevated and hidden, as the same Windows user who ran the old server.
#
# Safe by design:
#   * the old data folder is only COPIED, never changed or deleted (it stays as the backup);
#   * the database key is checked against the copied database before anything is switched;
#   * if any step fails, the old server is started again exactly as before.
#
# Exit codes: 0 moved, 10 no old data found, 11 the service already has its own data
# (moved before), 1 failed (old setup left running).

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

# Turns a value written in the old start script into a plain path: strips quotes and PowerShell
# back-ticks, and fills in $variables set earlier in the same script and $env: variables.
function Resolve-ScriptValue([string]$v, [hashtable]$vars) {
    if (-not $v) { return $null }
    $v = $v.Trim() -replace '`', ''
    $v = $v.Trim('"', "'", ' ', ',')
    for ($i = 0; $i -lt 5; $i++) {
        $v = [regex]::Replace($v, '\$\{?env:(\w+)\}?', { param($m) [Environment]::GetEnvironmentVariable($m.Groups[1].Value) })
        $v = [regex]::Replace($v, '\$\{?(\w+)\}?', { param($m)
                $n = $m.Groups[1].Value
                if ($vars.ContainsKey($n)) { $vars[$n] } else { $m.Value } })
    }
    $v = [Environment]::ExpandEnvironmentVariables($v)
    if ($v -match '\$') { return $null }   # something we could not fill in
    return $v
}

function Test-DataDir([string]$d) {
    return ($d -and (Test-Path -LiteralPath (Join-Path $d 'db\office.vkdb')))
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

    # 1. The old server that is running now: its command line holds the real data folder.
    $procs = Get-CimInstance Win32_Process -Filter "Name='vahikosha-server.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.ExecutablePath -ne $ServerExe }
    foreach ($p in $procs) {
        $m = [regex]::Match([string]$p.CommandLine, '(?i)--data-dir\s+(?:"([^"]+)"|(\S+))')
        if ($m.Success) {
            $d = if ($m.Groups[1].Success) { $m.Groups[1].Value } else { $m.Groups[2].Value }
            Log "running old server $($p.ProcessId) uses data folder: $d"
            if (-not $found.DataDir -and (Test-DataDir $d)) { $found.DataDir = $d }
        }
    }

    # 2. The old start script, with its $variables filled in.
    if ($found.Script -and (Test-Path -LiteralPath $found.Script)) {
        $src = Get-Content -LiteralPath $found.Script -Raw
        $vars = @{}
        foreach ($m in [regex]::Matches($src, '(?m)^\s*\$(\w+)\s*=\s*([''"])([^''"\r\n]*)\2\s*$')) {
            $vars[$m.Groups[1].Value] = Resolve-ScriptValue $m.Groups[3].Value $vars
        }
        if (-not $found.DataDir) {
            # "--data-dir", "`"$base\data`""   or   --data-dir "$base\data"   or   --data-dir C:\x
            $m = [regex]::Match($src, '(?i)--data-dir[''"]?\s*,?\s*(?:"`"([^`"]+)`""|"([^"]+)"|''([^'']+)''|(\S+))')
            if ($m.Success) {
                $raw = $null
                foreach ($g in 1..4) { if (-not $raw -and $m.Groups[$g].Success) { $raw = $m.Groups[$g].Value } }
                $d = Resolve-ScriptValue $raw $vars
                Log "start script data folder: $raw -> $d"
                if (Test-DataDir $d) { $found.DataDir = $d }
            }
        }
        $m = [regex]::Match($src, '(?i)VK_DB_KEY_FILE[''"]?\s*[=,]\s*([''"])([^''"]+)\1')
        if ($m.Success) {
            $k = Resolve-ScriptValue $m.Groups[2].Value $vars
            Log "start script key file: $($m.Groups[2].Value) -> $k"
            if ($k -and (Test-Path -LiteralPath $k)) { $found.KeyFile = $k }
        }
    }

    # 3. The places the hand-made setup used, newest database first.
    if (-not $found.DataDir) {
        $candidates = @(
            (Join-Path $env:LOCALAPPDATA 'Vahikosha-test\data'),
            (Join-Path $env:LOCALAPPDATA 'Packages\Claude_pzs8sxrjxfjjc\LocalCache\Local\Vahikosha-test\data')
        ) | Where-Object { Test-DataDir $_ }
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
    if (Test-Path -LiteralPath (Join-Path $NewDataDir 'setup-code.sha256')) {
        # An empty server that was never set up (the setup code is still waiting): set it aside.
        $aside = Join-Path $NewDataDir "unused-empty-$(Get-Date -Format 'yyyyMMdd-HHmmss')"
        New-Item -ItemType Directory -Force -Path $aside | Out-Null
        foreach ($p in @('db', 'keys', 'tls', 'setup-code.sha256')) {
            $t = Join-Path $NewDataDir $p
            if (Test-Path -LiteralPath $t) { Move-Item -LiteralPath $t -Destination $aside }
        }
        Log "the new server had only an empty, never-set-up database; set aside in $aside"
    }
    else {
        Log "the service already has its own data in $NewDataDir; not moving anything"
        exit 11
    }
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
