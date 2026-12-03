# Moves the hand-made Vahikosha shortcuts (.cmd files) off the Desktop, now that Vahikosha Sync
# replaces them. Only these exact names are touched, and they are moved (kept), never deleted.
param([Parameter(Mandatory = $true)][string]$KeepIn)

$names = @(
    'Vahikosha Connector.cmd',
    'Update Vahikosha Connector.cmd',
    'Install Vahikosha tunnel.cmd',
    'Start Vahikosha test.cmd'
)
$desktops = @([Environment]::GetFolderPath('Desktop'), (Join-Path $env:USERPROFILE 'Desktop')) | Select-Object -Unique
New-Item -ItemType Directory -Force -Path $KeepIn | Out-Null
foreach ($d in $desktops) {
    foreach ($n in $names) {
        $p = Join-Path $d $n
        if (Test-Path -LiteralPath $p) {
            Move-Item -LiteralPath $p -Destination (Join-Path $KeepIn $n) -Force -ErrorAction SilentlyContinue
        }
    }
}
exit 0
