# Installs an old version, updates it the way the app does, and uninstalls it.
#
# The release workflow runs this on a fresh computer. Do not run it on your own:
# it replaces and then removes the diskah installed there.
param(
    [Parameter(Mandatory)] [string] $Old,
    [Parameter(Mandatory)] [string] $OldVersion,
    [Parameter(Mandatory)] [string] $New,
    [Parameter(Mandatory)] [string] $NewVersion
)
$ErrorActionPreference = 'Stop'

$folder = "$env:LOCALAPPDATA\Programs\diskah"
$app = "$folder\diskah.exe"
$shortcut = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\diskah.lnk"
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{0F0C2B5E-6E0B-4C0B-9C39-2B1D6E6B7A41}_is1'
$silent = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'

function Confirm-That([string] $What, [bool] $Holds) {
    if (-not $Holds) { throw "Not so: $What" }
    Write-Host "OK: $What"
}

function Wait-Until([string] $What, [scriptblock] $Condition) {
    for ($i = 0; $i -lt 240; $i++) {
        if (& $Condition) { return Write-Host "OK: $What" }
        Start-Sleep -Milliseconds 250
    }
    $open = Get-Process diskah* | Format-List Id, Path, MainWindowTitle | Out-String
    throw "Not within a minute: $What`nStill open: $open"
}

function Get-InstalledVersion { (Get-ItemProperty $entry -ErrorAction Ignore).DisplayVersion }

# The installed app with its window open, not just starting.
function Get-App {
    Get-Process diskah -ErrorAction Ignore |
        Where-Object { $_.Path -eq $app -and $_.MainWindowHandle -ne 0 }
}

Write-Host "Installing $OldVersion"
$setup = Start-Process $Old $silent -Wait -PassThru
Confirm-That 'the installer succeeded' ($setup.ExitCode -eq 0)
Confirm-That "version $OldVersion is installed" ((Get-InstalledVersion) -eq $OldVersion)
Confirm-That 'it is in the Start menu' (Test-Path $shortcut)
Confirm-That 'it did not start by itself' (-not (Get-Process diskah -ErrorAction Ignore))

Write-Host "Updating to $NewVersion while it is open"
$first = Start-Process $app -PassThru
Wait-Until 'the window opens' { Get-App }
# As versions up to 0.2.0 do it, which want everything closed that is in the way.
$setup = Start-Process $New ($silent + '/CLOSEAPPLICATIONS') -Wait -PassThru
Confirm-That 'it is not replaced while it is open' ($setup.ExitCode -and
    -not $first.HasExited -and (Get-InstalledVersion) -eq $OldVersion)

# Virus scanners and others read programs too, and are none of the installer's business.
$env:READ = $app
$env:READING = "$env:TEMP\diskah-is-being-read"
$reader = Start-Process pwsh -PassThru -WindowStyle Hidden '-NoProfile', '-Command', @'
$file = [IO.File]::Open($env:READ, 'Open', 'Read', 'Read')
New-Item $env:READING
Start-Sleep 5
$file.Close()
Start-Sleep 600
'@
Wait-Until 'another program reads it' { Test-Path $env:READING }
$env:DISKAH_SETUP = (Resolve-Path $New).Path
# Not with `cargo test`, which ends every program that the test has started.
$tests = cargo test --workspace --locked --no-run --message-format json |
    ConvertFrom-Json | Where-Object { $_.executable -and $_.target.name -eq 'diskah' }
& $tests.executable run_the_installer_like_an_update --ignored
Confirm-That 'the update started' ($LASTEXITCODE -eq 0)
# The app closes itself then, but that was only a test of it.
Wait-Until 'the old window closes' {
    $first.Refresh()
    $first.HasExited -or ($first.CloseMainWindow() -and $false)
}
Wait-Until "version $NewVersion is installed" { (Get-InstalledVersion) -eq $NewVersion }
Wait-Until 'a new window opens' { Get-App }
Wait-Until 'the installer is gone' { -not (Get-Process diskah-setup* -ErrorAction Ignore) }
Confirm-That 'the other program was left alone' (-not $reader.HasExited)
$reader | Stop-Process -Force
Remove-Item $env:READING

Write-Host 'Uninstalling'
$uninstaller = "$folder\unins000.exe"
Start-Process $uninstaller $silent -Wait
Confirm-That 'it stays installed while it is open' ((Test-Path $app) -and (Get-InstalledVersion))
Get-App | Stop-Process -Force
Wait-Until 'it is closed' { -not (Get-Process diskah -ErrorAction Ignore) }
Start-Process $uninstaller $silent -Wait
Wait-Until 'nothing is left' {
    -not ((Test-Path $folder) -or (Test-Path $shortcut) -or (Test-Path $entry))
}
