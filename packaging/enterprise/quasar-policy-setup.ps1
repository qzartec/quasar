[CmdletBinding()]
param(
    [ValidateSet("none", "ssh-only", "airgapped")]
    [string]$Preset,
    [switch]$HideDisabledUi,
    [bool]$HideDisabledUiValue,
    [switch]$DisableSsh,
    [switch]$DisableSftp,
    [switch]$DisableScp,
    [switch]$DisableRdp,
    [switch]$DisableVnc,
    [switch]$DisableFtp,
    [switch]$DisableSmb,
    [switch]$DisableNfs,
    [switch]$DisableS3,
    [switch]$DisableTelnet,
    [switch]$DisableSerial,
    [switch]$DisableWinRm,
    [switch]$DisableScanners,
    [switch]$DisableNetworkScanner,
    [switch]$DisablePing,
    [switch]$DisableTraceroute,
    [switch]$DisableWol,
    [switch]$DisableLocalServers,
    [switch]$DisableEmbeddedBrowser,
    [switch]$DisableLocalCliCtl,
    [switch]$DisableAi,
    [switch]$DisableUpdates,
    [switch]$DisableOnlineMaps,
    [switch]$DisablePasswordSaving,
    [switch]$DisableConnectionExport,
    [bool]$AllowSsh,
    [bool]$AllowSftp,
    [bool]$AllowScp,
    [bool]$AllowRdp,
    [bool]$AllowVnc,
    [bool]$AllowFtp,
    [bool]$AllowSmb,
    [bool]$AllowNfs,
    [bool]$AllowS3,
    [bool]$AllowTelnet,
    [bool]$AllowSerial,
    [bool]$AllowWinRm,
    [bool]$AllowNetworkScanner,
    [bool]$AllowPing,
    [bool]$AllowTraceroute,
    [bool]$AllowWol,
    [bool]$AllowLocalServers,
    [bool]$AllowEmbeddedBrowser,
    [bool]$AllowLocalCliCtl,
    [bool]$AllowAiAssistant,
    [bool]$AllowAutoUpdate,
    [bool]$AllowOnlineMaps,
    [bool]$AllowPasswordSaving,
    [bool]$AllowConnectionExport,
    [switch]$Reset
)

$ErrorActionPreference = 'Stop'

$principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw "Administrator privileges are required to modify HKLM\SOFTWARE\Policies\QZARTEC\QUASAR. Re-run in an elevated PowerShell session."
}

$regPath = "HKLM:\SOFTWARE\Policies\QZARTEC\QUASAR"

if ($Reset) {
    if (Test-Path -LiteralPath $regPath) {
        Remove-Item -LiteralPath $regPath -Recurse -Force
        Write-Host "Removed enterprise policy key: $regPath"
    } else {
        Write-Host "Enterprise policy key does not exist: $regPath"
    }
    exit 0
}

if (-not (Test-Path -LiteralPath $regPath)) {
    New-Item -Path $regPath -Force | Out-Null
}

function Set-PolicyDword {
    param(
        [string]$Name,
        [int]$Value
    )
    New-ItemProperty -LiteralPath $regPath -Name $Name -PropertyType DWord -Value $Value -Force | Out-Null
}

$applied = @()

if ($PSBoundParameters.ContainsKey('Preset')) {
    New-ItemProperty -LiteralPath $regPath -Name "Preset" -PropertyType String -Value $Preset -Force | Out-Null
    $applied += "Preset=$Preset"
}
if ($HideDisabledUi) {
    Set-PolicyDword -Name "HideDisabledUi" -Value 1
    $applied += "HideDisabledUi=1"
}
if ($PSBoundParameters.ContainsKey('HideDisabledUiValue')) {
    $v = if ($HideDisabledUiValue) { 1 } else { 0 }
    Set-PolicyDword -Name "HideDisabledUi" -Value $v
    $applied += "HideDisabledUi=$v"
}
if ($DisableScanners) {
    Set-PolicyDword -Name "AllowNetworkScanner" -Value 0
    Set-PolicyDword -Name "AllowPing" -Value 0
    Set-PolicyDword -Name "AllowTraceroute" -Value 0
    Set-PolicyDword -Name "AllowWol" -Value 0
    $applied += "AllowNetworkScanner=0, AllowPing=0, AllowTraceroute=0, AllowWol=0"
}

$disableMap = @(
    @{ Switch = $DisableSsh; Reg = "AllowSsh" },
    @{ Switch = $DisableSftp; Reg = "AllowSftp" },
    @{ Switch = $DisableScp; Reg = "AllowScp" },
    @{ Switch = $DisableRdp; Reg = "AllowRdp" },
    @{ Switch = $DisableVnc; Reg = "AllowVnc" },
    @{ Switch = $DisableFtp; Reg = "AllowFtp" },
    @{ Switch = $DisableSmb; Reg = "AllowSmb" },
    @{ Switch = $DisableNfs; Reg = "AllowNfs" },
    @{ Switch = $DisableS3; Reg = "AllowS3" },
    @{ Switch = $DisableTelnet; Reg = "AllowTelnet" },
    @{ Switch = $DisableSerial; Reg = "AllowSerial" },
    @{ Switch = $DisableWinRm; Reg = "AllowWinRm" },
    @{ Switch = $DisableNetworkScanner; Reg = "AllowNetworkScanner" },
    @{ Switch = $DisablePing; Reg = "AllowPing" },
    @{ Switch = $DisableTraceroute; Reg = "AllowTraceroute" },
    @{ Switch = $DisableWol; Reg = "AllowWol" },
    @{ Switch = $DisableLocalServers; Reg = "AllowLocalServers" },
    @{ Switch = $DisableEmbeddedBrowser; Reg = "AllowEmbeddedBrowser" },
    @{ Switch = $DisableLocalCliCtl; Reg = "AllowLocalCliCtl" },
    @{ Switch = $DisableAi; Reg = "AllowAiAssistant" },
    @{ Switch = $DisableUpdates; Reg = "AllowAutoUpdate" },
    @{ Switch = $DisableOnlineMaps; Reg = "AllowOnlineMaps" },
    @{ Switch = $DisablePasswordSaving; Reg = "AllowPasswordSaving" },
    @{ Switch = $DisableConnectionExport; Reg = "AllowConnectionExport" }
)
foreach ($item in $disableMap) {
    if ($item.Switch) {
        Set-PolicyDword -Name $item.Reg -Value 0
        $applied += "$($item.Reg)=0"
    }
}

$allowNames = @(
    "AllowSsh", "AllowSftp", "AllowScp", "AllowRdp", "AllowVnc", "AllowFtp",
    "AllowSmb", "AllowNfs", "AllowS3", "AllowTelnet", "AllowSerial", "AllowWinRm",
    "AllowNetworkScanner", "AllowPing", "AllowTraceroute", "AllowWol",
    "AllowLocalServers", "AllowEmbeddedBrowser", "AllowLocalCliCtl", "AllowAiAssistant",
    "AllowAutoUpdate", "AllowOnlineMaps", "AllowPasswordSaving", "AllowConnectionExport"
)
foreach ($name in $allowNames) {
    if ($PSBoundParameters.ContainsKey($name)) {
        $v = if ([bool]$PSBoundParameters[$name]) { 1 } else { 0 }
        Set-PolicyDword -Name $name -Value $v
        $applied += "$name=$v"
    }
}

if ($applied.Count -eq 0) {
    Write-Host "No policy parameters were provided. Specify -Preset, -Allow* `$true|`$false, -Disable*, -HideDisabledUi, or -Reset."
    exit 1
}

Write-Host "Applied QUASAR Terminal enterprise policy to $regPath :"
foreach ($entry in $applied) {
    Write-Host "  - $entry"
}
