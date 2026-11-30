# Cargo owns the build, install root and package registration. A running Windows
# image can be renamed to a backup, but Cargo cannot directly replace its name.
$ErrorActionPreference = 'Stop'
$command, $commandArgs = $args
if ($command -ne 'cargo') { throw 'Expected the Cargo install command from just.' }
$command = (Get-Command cargo -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
$destination = $null

# Use Cargo's actual destination, including install.root from its config.
# Forward build output as it arrives. Only recover a failed replacement of a
# known running image; a build failure must leave the installation alone.
# Windows PowerShell 5 wraps redirected native stderr as error records.
$ErrorActionPreference = 'Continue'
& $command @commandArgs --color never 2>&1 | ForEach-Object {
    $line = $_.ToString()
    Write-Host $line
    if ($line -match '^\s*Replacing (.+[\\/]magistr\.exe)$') {
        $destination = $Matches[1]
    }
}
$exitCode = $LASTEXITCODE
$ErrorActionPreference = 'Stop'
if ($destination -and $exitCode -ne 0) {
    $running = Get-Process -Name magistr -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq $destination }
    if (!$running) { exit $exitCode }

    Write-Host 'Magistr is running. Retrying the update while existing sessions keep their current version.'
    $suffix = [Guid]::NewGuid().ToString('N')
    $copy = "$destination.$suffix.tmp"
    $backup = "$destination.$suffix.running"
    try {
        # The public name always exists and still runs the prior version if the
        # install is interrupted. Existing processes keep the original image.
        [IO.File]::Copy($destination, $copy)
        [IO.File]::Replace($copy, $destination, $backup)
    } finally {
        [IO.File]::Delete($copy)
    }
    & $command @commandArgs
    $exitCode = $LASTEXITCODE
}

if ($destination) {
    # Windows releases retired images when their last process exits.
    Get-ChildItem -LiteralPath ([IO.Path]::GetDirectoryName($destination)) -Filter 'magistr.exe.*.running' -File |
        Where-Object { $_.Name -match '^magistr\.exe\.[a-f0-9]{32}\.running$' } |
        ForEach-Object {
            try { [IO.File]::Delete($_.FullName) }
            catch [UnauthorizedAccessException] { Write-Verbose "Still in use: $_" }
            catch [IO.IOException] { Write-Verbose "Still in use: $_" }
        }
}
exit $exitCode
