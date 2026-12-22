# Runs steamvr.ps1 against a stand-in for Windows and ALVR. Works on Linux and Windows:
#   pwsh scripts/tests/steamvr.tests.ps1
$ErrorActionPreference = 'Stop'
$script = Join-Path $PSScriptRoot '..' 'steamvr.ps1'
$root = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid())
$realTestPath = Get-Command Test-Path -CommandType Cmdlet
$failed = 0

# Functions win over cmdlets with the same name, so the script calls these.
function Test-Path {
    param($LiteralPath)
    if ($LiteralPath -like 'Registry::*') { return $global:steam }
    & $realTestPath -LiteralPath $LiteralPath
}
function Get-Process { param($Name, $ErrorAction) $global:running | Where-Object { $_ -eq $Name } }
function Start-Process { param($FilePath, $WindowStyle) $global:started += Split-Path -Leaf $FilePath }
function Start-Sleep { param($Milliseconds) }
function Invoke-WebRequest {
    param($Uri, $Headers, $Method, $ContentType, $Body, $TimeoutSec, [switch]$UseBasicParsing)
    if ($Headers['X-ALVR'] -ne 'true') { throw 'ALVR requires this header' }
    if ($Uri -eq 'http://127.0.0.1:8082/api/ping') {
        $global:pings++
        if ($global:pings -lt $global:answersAt) { throw 'connection refused' }
    }
    elseif ($Uri -eq 'http://127.0.0.1:8082/api/dashboard-request' -and $Method -eq 'Post') {
        if ($global:refuse) { throw 'bad request' }
        $global:bodies += $Body
    }
    else { throw "unexpected address $Uri" }
}

function Start-Case([string]$Driver) {
    $env:LOCALAPPDATA = Join-Path $root ([Guid]::NewGuid())
    $global:steam = $true; $global:refuse = $false; $global:answersAt = 3; $global:pings = 0
    $global:running = @(); $global:started = @(); $global:bodies = @()
    $alvr = Join-Path $env:LOCALAPPDATA 'Å alvr'
    $null = New-Item -ItemType Directory -Force $alvr, (Join-Path $env:LOCALAPPDATA 'openvr')
    Set-Content (Join-Path $alvr 'ALVR Dashboard.exe') ''
    Set-Content (Join-Path $alvr 'driver.vrdrivermanifest') (@{ name = $Driver } | ConvertTo-Json)
    $drivers = @{ external_drivers = @('/no/such/folder', $alvr) } | ConvertTo-Json
    Set-Content (Join-Path $env:LOCALAPPDATA 'openvr/openvrpaths.vrpath') $drivers
}

function Assert-Same($Actual, $Expected, [string]$What) {
    if (($Actual -join '|') -ceq ($Expected -join '|')) { "ok: $What" }
    else { "FAILED: $What`n  wanted $($Expected -join '|')`n  got    $($Actual -join '|')"; $script:failed++ }
}
function Get-Problem { (& $script -TimeoutSeconds 1 | ConvertFrom-Json).problem }

try {
    Start-Case 'alvr_server'
    Assert-Same (& $script) '{"state":"ready"}' 'starts'
    Assert-Same $global:started @('ALVR Dashboard.exe', '250820') 'starts the dashboard and SteamVR'
    # To check the requests against ALVR's own code.
    if ($env:DUMP_BODIES) { Set-Content $env:DUMP_BODIES $global:bodies }
    $sent = $global:bodies | ForEach-Object { $_ | ConvertFrom-Json }
    Assert-Same @($sent[0].SetValues[0].path.Name) @('session_settings', 'connection', 'stream_protocol', 'variant') 'path of the setting'
    Assert-Same $sent[0].SetValues[0].value 'Tcp' 'video over TCP'
    Assert-Same $sent[1].UpdateClientList.action.AddIfMissing.manual_ips '127.0.0.2' 'adds the headset'
    Assert-Same $sent[2].UpdateClientList.action.SetManualIps '127.0.0.2' 'corrects an old address'
    Assert-Same $sent[3].UpdateClientList.action 'Trust' 'trusts the headset'

    Start-Case 'alvr_server'; $global:answersAt = 0
    Assert-Same (& $script) '{"state":"ready"}' 'already running'
    Assert-Same $global:started @() 'starts nothing twice'
    Start-Case 'alvr_server'; $global:steam = $false
    Assert-Same (Get-Problem) 'steam_missing' 'no Steam'
    Start-Case 'something_else'
    Assert-Same (Get-Problem) 'alvr_missing' 'no ALVR'
    Assert-Same $global:started @() 'starts nothing without ALVR'
    Start-Case 'alvr_server'; Remove-Item -Recurse (Join-Path $env:LOCALAPPDATA 'openvr')
    Assert-Same (Get-Problem) 'steamvr_missing' 'no SteamVR'
    Start-Case 'alvr_server'; $global:answersAt = [int]::MaxValue
    Assert-Same (Get-Problem) 'alvr_no_answer' 'SteamVR does not start'
    Start-Case 'alvr_server'; $global:refuse = $true
    Assert-Same (Get-Problem) 'alvr_refused' 'ALVR refuses the settings'
}
finally { Remove-Item -Recurse -Force $root -ErrorAction SilentlyContinue }
if ($failed) { exit 1 }
