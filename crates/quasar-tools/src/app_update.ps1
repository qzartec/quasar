param(
    [Parameter(Mandatory=$true)][ValidateSet('Prepare','Install')][string]$Mode,
    [string]$Stage = ''
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
try { [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false) } catch {}
try {
    [Threading.Thread]::CurrentThread.CurrentUICulture = [Globalization.CultureInfo]::InvariantCulture
    [Threading.Thread]::CurrentThread.CurrentCulture = [Globalization.CultureInfo]::InvariantCulture
} catch {}
try {
    Add-Type -Namespace 'QuasarWin32' -Name 'Locale' -MemberDefinition '[DllImport("kernel32.dll")] public static extern ushort SetThreadUILanguage(ushort langId);' -ErrorAction SilentlyContinue
    [void][QuasarWin32.Locale]::SetThreadUILanguage(0x0409)
} catch {}
$stageDir = if ($Stage) { $Stage } elseif ($PSScriptRoot) { $PSScriptRoot } else { (Get-Location).Path }
$plan = Get-Content -LiteralPath (Join-Path $stageDir 'plan.json') -Raw -Encoding UTF8 | ConvertFrom-Json
$payload = Join-Path $stageDir 'payload'
$install = [IO.Path]::GetDirectoryName($plan.exe)
$legacyExe = "QUASAR-$($plan.version).exe"
$script:newExe = 'QUASAR.exe'
$script:protocolLog = if ($plan.PSObject.Properties['protocol_log'] -and -not [string]::IsNullOrWhiteSpace([string]$plan.protocol_log)) { [string]$plan.protocol_log } else { '' }

function Write-ProtocolLog([string]$message) {
    if (-not $script:protocolLog) { return }
    try {
        $ts = [DateTimeOffset]::Now.ToString('yyyy-MM-dd HH:mm:ss.fff zzz', [Globalization.CultureInfo]::InvariantCulture)
        $line = "[$ts] [PS:$Mode] $message`n"
        [IO.File]::AppendAllText($script:protocolLog, $line, [Text.UTF8Encoding]::new($false))
    } catch {}
}

$script:sha256Engine = [Security.Cryptography.SHA256]::Create()

function Get-FastFileSha256([string]$path) {
    $fs = [IO.File]::OpenRead($path)
    try {
        $hash = $script:sha256Engine.ComputeHash($fs)
        return [BitConverter]::ToString($hash).Replace('-', '')
    } finally {
        $fs.Dispose()
    }
}

$script:uiForm = $null
$script:uiStepMarkers = @()
$script:uiStepLabels = @()
$script:uiBarPanel = $null
$script:uiDetailLabel = $null
$script:uiPctLabel = $null
$script:uiProgress = 0
$script:uiBarMode = 'normal'
$script:uiLastPump = [Diagnostics.Stopwatch]::StartNew()
$script:uiIcon = $null

function Get-UiText([string]$name, [string]$fallback) {
    if ($plan.PSObject.Properties['ui'] -and $plan.ui -and $plan.ui.PSObject.Properties[$name]) {
        $v = [string]$plan.ui.$name
        if (-not [string]::IsNullOrWhiteSpace($v)) { return $v }
    }
    return $fallback
}

function Initialize-InstallerUi {
    if (-not [Environment]::UserInteractive -or $env:QUASAR_UPDATE_NO_UI -eq '1') { return }
    try {
        try {
            Add-Type -Namespace 'QuasarWin32' -Name 'UiNative' -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
[DllImport("dwmapi.dll")] public static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int attrValue, int attrSize);
'@ -ErrorAction SilentlyContinue
            if (-not [QuasarWin32.UiNative]::SetProcessDpiAwarenessContext([IntPtr](-4))) {
                [void][QuasarWin32.UiNative]::SetProcessDPIAware()
            }
        } catch {}

        Add-Type -AssemblyName System.Windows.Forms
        Add-Type -AssemblyName System.Drawing
        [Windows.Forms.Application]::EnableVisualStyles()

        $dpiScale = 1.0
        try {
            $tmpBmp = [Drawing.Bitmap]::new(1, 1)
            $tmpG = [Drawing.Graphics]::FromImage($tmpBmp)
            $dpiScale = [Math]::Max(1.0, $tmpG.DpiX / 96.0)
            $tmpG.Dispose()
            $tmpBmp.Dispose()
        } catch {}
        $s = { param([double]$px) [int][Math]::Round($px * $dpiScale) }

        $bgMain = [Drawing.Color]::FromArgb(18, 22, 20)
        $bgHeader = [Drawing.Color]::FromArgb(24, 30, 27)
        $borderCol = [Drawing.Color]::FromArgb(40, 54, 46)
        $textPrimary = [Drawing.Color]::FromArgb(236, 244, 238)
        $textMuted = [Drawing.Color]::FromArgb(124, 142, 132)
        $accentGreen = [Drawing.Color]::FromArgb(76, 224, 118)

        $form = [Windows.Forms.Form]::new()
        $form.Text = if ($plan.title) { [string]$plan.title } else { 'QUASAR Update' }
        $form.StartPosition = [Windows.Forms.FormStartPosition]::CenterScreen
        $form.FormBorderStyle = [Windows.Forms.FormBorderStyle]::FixedDialog
        $form.MaximizeBox = $false
        $form.MinimizeBox = $true
        $form.ControlBox = $false
        $form.ShowInTaskbar = $true
        $form.TopMost = $false
        $form.BackColor = $bgMain
        $form.ForeColor = $textPrimary
        $form.ClientSize = [Drawing.Size]::new((& $s 500), (& $s 312))
        $form.Font = [Drawing.Font]::new('Segoe UI', 9.5)

        $icoCandidates = @(
            (Join-Path $payload 'codebase.ico'),
            (Join-Path $install 'codebase.ico')
        )
        foreach ($icoPath in $icoCandidates) {
            if ([IO.File]::Exists($icoPath)) {
                try {
                    $script:uiIcon = [Drawing.Icon]::new($icoPath)
                    $form.Icon = $script:uiIcon
                    break
                } catch {}
            }
        }

        $header = [Windows.Forms.Panel]::new()
        $header.Location = [Drawing.Point]::new(0, 0)
        $header.Size = [Drawing.Size]::new((& $s 500), (& $s 68))
        $header.BackColor = $bgHeader
        $header.Add_Paint({
            param($sender, $e)
            $pen = [Drawing.Pen]::new([Drawing.Color]::FromArgb(40, 54, 46), 1)
            $e.Graphics.DrawLine($pen, 0, $sender.Height - 1, $sender.Width, $sender.Height - 1)
            $pen.Dispose()
        })

        $textLeft = & $s 20
        if ($script:uiIcon) {
            $pic = [Windows.Forms.PictureBox]::new()
            $pic.Location = [Drawing.Point]::new((& $s 20), (& $s 18))
            $pic.Size = [Drawing.Size]::new((& $s 32), (& $s 32))
            $pic.SizeMode = [Windows.Forms.PictureBoxSizeMode]::StretchImage
            $pic.Image = $script:uiIcon.ToBitmap()
            $header.Controls.Add($pic)
            $textLeft = & $s 64
        }

        $titleLbl = [Windows.Forms.Label]::new()
        $titleLbl.Text = if ($plan.title) { [string]$plan.title } else { 'QUASAR Update' }
        $titleLbl.Font = [Drawing.Font]::new('Segoe UI', 12.0, [Drawing.FontStyle]::Bold)
        $titleLbl.ForeColor = $textPrimary
        $titleLbl.AutoSize = $false
        $titleLbl.Location = [Drawing.Point]::new($textLeft, (& $s 12))
        $titleLbl.Size = [Drawing.Size]::new((& $s 420), (& $s 24))
        $header.Controls.Add($titleLbl)

        $verLbl = [Windows.Forms.Label]::new()
        $verLbl.Text = "v$($plan.current_version)  ->  v$($plan.version)"
        $verLbl.Font = [Drawing.Font]::new('Consolas', 9.5)
        $verLbl.ForeColor = $accentGreen
        $verLbl.AutoSize = $false
        $verLbl.Location = [Drawing.Point]::new($textLeft, (& $s 38))
        $verLbl.Size = [Drawing.Size]::new((& $s 420), (& $s 20))
        $header.Controls.Add($verLbl)
        $form.Controls.Add($header)

        $stepTexts = @(
            (Get-UiText 'step_wait' 'Waiting for QUASAR to close...'),
            (Get-UiText 'step_verify' 'Verifying update package integrity...'),
            (Get-UiText 'step_backup' 'Backing up current version...'),
            (Get-UiText 'step_install' 'Installing update files...'),
            (Get-UiText 'step_launch' 'Launching updated QUASAR...')
        )

        $script:uiStepMarkers = @()
        $script:uiStepLabels = @()
        $y = & $s 84
        for ($i = 0; $i -lt $stepTexts.Count; $i++) {
            $marker = [Windows.Forms.Label]::new()
            $marker.Text = [char]0x25CB
            $marker.Font = [Drawing.Font]::new('Segoe UI Symbol', 10.0, [Drawing.FontStyle]::Bold)
            $marker.ForeColor = [Drawing.Color]::FromArgb(76, 91, 83)
            $marker.TextAlign = [Drawing.ContentAlignment]::MiddleCenter
            $marker.Location = [Drawing.Point]::new((& $s 20), $y)
            $marker.Size = [Drawing.Size]::new((& $s 22), (& $s 24))
            $form.Controls.Add($marker)
            $script:uiStepMarkers += $marker

            $lbl = [Windows.Forms.Label]::new()
            $lbl.Text = $stepTexts[$i]
            $lbl.Font = [Drawing.Font]::new('Segoe UI', 9.5)
            $lbl.ForeColor = [Drawing.Color]::FromArgb(106, 123, 114)
            $lbl.TextAlign = [Drawing.ContentAlignment]::MiddleLeft
            $lbl.AutoEllipsis = $true
            $lbl.Location = [Drawing.Point]::new((& $s 46), $y)
            $lbl.Size = [Drawing.Size]::new((& $s 434), (& $s 24))
            $form.Controls.Add($lbl)
            $script:uiStepLabels += $lbl

            $y += & $s 26
        }

        $barPanel = [Windows.Forms.Panel]::new()
        $barPanel.Location = [Drawing.Point]::new((& $s 20), (& $s 228))
        $barPanel.Size = [Drawing.Size]::new((& $s 460), (& $s 18))
        $barPanel.BackColor = [Drawing.Color]::FromArgb(28, 36, 32)
        try {
            $prop = [Windows.Forms.Control].GetProperty('DoubleBuffered', [Reflection.BindingFlags]'Instance,NonPublic')
            if ($prop) { $prop.SetValue($barPanel, $true, $null) }
        } catch {}
        $barPanel.Add_Paint({
            param($sender, $e)
            $g = $e.Graphics
            $w = $sender.Width
            $h = $sender.Height
            $trackBrush = [Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(28, 36, 32))
            $g.FillRectangle($trackBrush, 0, 0, $w, $h)
            $trackBrush.Dispose()

            $pct = [Math]::Max(0, [Math]::Min(100, [int]$script:uiProgress))
            $fillW = [int][Math]::Round(($w - 2) * ($pct / 100.0))
            if ($fillW -gt 0) {
                $fillCol = if ($script:uiBarMode -eq 'rollback') {
                    [Drawing.Color]::FromArgb(229, 148, 43)
                } elseif ($script:uiBarMode -eq 'error') {
                    [Drawing.Color]::FromArgb(224, 82, 82)
                } else {
                    [Drawing.Color]::FromArgb(76, 224, 118)
                }
                $fillBrush = [Drawing.SolidBrush]::new($fillCol)
                $g.FillRectangle($fillBrush, 1, 1, $fillW, $h - 2)
                $fillBrush.Dispose()
            }
            $pen = [Drawing.Pen]::new([Drawing.Color]::FromArgb(45, 61, 52), 1)
            $g.DrawRectangle($pen, 0, 0, $w - 1, $h - 1)
            $pen.Dispose()
        })
        $form.Controls.Add($barPanel)
        $script:uiBarPanel = $barPanel

        $detailLbl = [Windows.Forms.Label]::new()
        $detailLbl.Text = ''
        $detailLbl.Font = [Drawing.Font]::new('Consolas', 8.5)
        $detailLbl.ForeColor = $textMuted
        $detailLbl.AutoEllipsis = $true
        $detailLbl.Location = [Drawing.Point]::new((& $s 20), (& $s 252))
        $detailLbl.Size = [Drawing.Size]::new((& $s 380), (& $s 20))
        $form.Controls.Add($detailLbl)
        $script:uiDetailLabel = $detailLbl

        $pctLbl = [Windows.Forms.Label]::new()
        $pctLbl.Text = '0%'
        $pctLbl.Font = [Drawing.Font]::new('Consolas', 9.0, [Drawing.FontStyle]::Bold)
        $pctLbl.ForeColor = [Drawing.Color]::FromArgb(215, 231, 220)
        $pctLbl.TextAlign = [Drawing.ContentAlignment]::TopRight
        $pctLbl.Location = [Drawing.Point]::new((& $s 404), (& $s 251))
        $pctLbl.Size = [Drawing.Size]::new((& $s 76), (& $s 20))
        $form.Controls.Add($pctLbl)
        $script:uiPctLabel = $pctLbl

        $noticeLbl = [Windows.Forms.Label]::new()
        $noticeLbl.Text = Get-UiText 'notice' 'Do not turn off your computer until the update finishes.'
        $noticeLbl.Font = [Drawing.Font]::new('Segoe UI', 8.5)
        $noticeLbl.ForeColor = $textMuted
        $noticeLbl.AutoEllipsis = $true
        $noticeLbl.Location = [Drawing.Point]::new((& $s 20), (& $s 280))
        $noticeLbl.Size = [Drawing.Size]::new((& $s 460), (& $s 20))
        $form.Controls.Add($noticeLbl)

        $form.Show()
        try {
            $dark = 1
            if ([QuasarWin32.UiNative]::DwmSetWindowAttribute($form.Handle, 20, [ref]$dark, 4) -ne 0) {
                [void][QuasarWin32.UiNative]::DwmSetWindowAttribute($form.Handle, 19, [ref]$dark, 4)
            }
        } catch {}
        $form.Refresh()
        [Windows.Forms.Application]::DoEvents()
        $script:uiForm = $form
    } catch {
        $script:uiForm = $null
    }
}

function Update-InstallerUi(
    [int]$stepIndex = -1,
    [int]$percent = -1,
    [string]$detail = $null,
    [string]$barMode = '',
    [switch]$Force
) {
    if (-not $script:uiForm -or $script:uiForm.IsDisposed) { return }
    if (-not $Force -and $script:uiLastPump.ElapsedMilliseconds -lt 40) { return }
    try {
        if ($barMode) { $script:uiBarMode = $barMode }
        if ($stepIndex -ge 0) {
            for ($i = 0; $i -lt $script:uiStepMarkers.Count; $i++) {
                $m = $script:uiStepMarkers[$i]
                $l = $script:uiStepLabels[$i]
                if ($i -lt $stepIndex) {
                    $m.Text = [char]0x2713
                    $m.ForeColor = [Drawing.Color]::FromArgb(76, 224, 118)
                    $l.ForeColor = [Drawing.Color]::FromArgb(168, 190, 176)
                    if ($l.Font.Bold) { $l.Font = [Drawing.Font]::new('Segoe UI', 9.5) }
                } elseif ($i -eq $stepIndex) {
                    $m.Text = [char]0x25CF
                    $m.ForeColor = if ($script:uiBarMode -eq 'rollback') {
                        [Drawing.Color]::FromArgb(229, 148, 43)
                    } else {
                        [Drawing.Color]::FromArgb(76, 224, 118)
                    }
                    $l.ForeColor = [Drawing.Color]::FromArgb(244, 250, 246)
                    if (-not $l.Font.Bold) { $l.Font = [Drawing.Font]::new('Segoe UI', 9.5, [Drawing.FontStyle]::Bold) }
                } else {
                    $m.Text = [char]0x25CB
                    $m.ForeColor = [Drawing.Color]::FromArgb(76, 91, 83)
                    $l.ForeColor = [Drawing.Color]::FromArgb(106, 123, 114)
                    if ($l.Font.Bold) { $l.Font = [Drawing.Font]::new('Segoe UI', 9.5) }
                }
            }
        }
        if ($percent -ge 0) {
            $clamped = [Math]::Max(0, [Math]::Min(100, $percent))
            $script:uiProgress = $clamped
            $script:uiPctLabel.Text = "$clamped%"
            $script:uiBarPanel.Invalidate()
        }
        if ($null -ne $detail) {
            $script:uiDetailLabel.Text = $detail
        }
        [Windows.Forms.Application]::DoEvents()
        $script:uiLastPump.Restart()
    } catch {}
}

function Close-InstallerUi {
    try {
        if ($script:uiForm -and -not $script:uiForm.IsDisposed) {
            $script:uiForm.Close()
            $script:uiForm.Dispose()
        }
    } catch {}
    $script:uiForm = $null
    try {
        if ($script:uiIcon) { $script:uiIcon.Dispose() }
    } catch {}
    $script:uiIcon = $null
}

function Wait-ProcessExitResponsive($proc, [DateTime]$deadline, [string]$timeoutMessage) {
    while (-not $proc.WaitForExit(100)) {
        Update-InstallerUi -Force
        if ([DateTime]::UtcNow -ge $deadline) {
            throw $timeoutMessage
        }
    }
}

function Set-PackageExecutable($paths) {
    $matches = @($paths | Where-Object { $_ -ceq 'QUASAR.exe' -or $_ -ceq $legacyExe })
    if ($matches.Count -ne 1) { throw 'Expected exactly one QUASAR executable in the package' }
    $script:newExe = $matches[0]
}

function Assert-PlainPath([string]$path) {
    for ($item = $path; $item; $item = [IO.Path]::GetDirectoryName($item)) {
        try {
            $attributes = [IO.File]::GetAttributes($item)
            if ($attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw "Unexpected reparse point: $item"
            }
        } catch [IO.FileNotFoundException], [IO.DirectoryNotFoundException] {}
    }
}

function Assert-ReleasePath([string]$path) {
    if ([string]::IsNullOrWhiteSpace($path) -or $path.Contains('\') -or $path.Contains(':') -or $path.StartsWith('/') -or $path.EndsWith('/')) {
        throw "Invalid package path: $path"
    }
    if ($path -notmatch '^(?:[a-zA-Z0-9_.+@ -]+/)*[a-zA-Z0-9_.+@ -]+$') {
        throw "Invalid package path: $path"
    }
    $forbiddenNames = @(
        'CodeBase', 'CodeBase-data', 'quasar-data', 'credentials.vault.json',
        'sessions.json', 'macros.json', 'known_hosts', 'ctl.token', 'policy.json',
        'storage-location.json', 'appearance.json', 'language.json'
    )
    foreach ($component in $path.Split('/')) {
        if ($component -eq '.' -or $component -eq '..' -or
            $component -match '[. ]$|^(?:CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])(?:\.|$)') {
            throw "Invalid package component: $component"
        }
        if ($component -iin $forbiddenNames) {
            throw "Package path targets protected profile data: $path"
        }
    }
    if ($path -ceq $newExe -or $path -cin @('manifest.json','README.txt','LICENSE.txt','NOTICE','RELEASE-NOTES.md',
        'AI-AGENT-GUIDE.md','llms.txt','THIRD-PARTY-NOTICES.txt','sbom.cdx.json','codebase.ico') -or
        $path -match '^[^/]+\.dll$') {
        return
    }
    if ($path -cmatch '^(licenses|sources)/') {
        $ext = [IO.Path]::GetExtension($path)
        $blockedExts = @(
            '.exe', '.dll', '.ps1', '.psm1', '.psd1', '.bat', '.cmd', '.vbs', '.vbe',
            '.js', '.jse', '.wsf', '.wsh', '.msi', '.msp', '.com', '.scr', '.hta',
            '.lnk', '.reg', '.pif', '.sh'
        )
        if ($ext -and ($ext -iin $blockedExts)) {
            throw "Disallowed extension in package path: $path"
        }
        return
    }
    throw "Unexpected package path: $path"
}

function Read-Manifest {
    $manifestPath = Join-Path $payload 'manifest.json'
    Assert-PlainPath $manifestPath
    if ((Get-Item -LiteralPath $manifestPath).Length -gt 8MB) {
        throw 'Release manifest is too large'
    }
    $manifest = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($manifest.schema_version -ne 2 -or $manifest.application -cne 'QUASAR' -or
        $manifest.version -cne $plan.version -or $manifest.archive -cne "QUASAR-$($plan.version)-win64.zip") {
        throw 'Release manifest does not match the selected release'
    }
    return $manifest
}

function Read-InstalledPaths {
    $manifestPath = Join-Path $install 'manifest.json'
    Assert-PlainPath $manifestPath
    $paths = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    if (-not [IO.File]::Exists($manifestPath)) { return ,$paths }
    if ((Get-Item -LiteralPath $manifestPath).Length -gt 8MB) { throw 'Installed manifest is too large' }
    $manifest = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($manifest.schema_version -ne 2 -or $manifest.application -cne 'QUASAR' -or
        $manifest.version -cne $plan.current_version -or
        (Get-FastFileSha256 $plan.exe) -ine $manifest.source_exe_sha256) {
        throw 'Expected a QUASAR ZIP installation matching its manifest'
    }
    foreach ($entry in $manifest.files) { [void]$paths.Add($entry.path) }
    [void]$paths.Add('manifest.json')
    return ,$paths
}

function Assert-Destination([string]$path, [string]$destination, $installedPaths) {
    Assert-PlainPath $destination
    $installRoot = [IO.Path]::GetFullPath($install).TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
    $fullDestination = [IO.Path]::GetFullPath($destination)
    if (-not $fullDestination.StartsWith($installRoot, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Destination escapes installation directory: $destination"
    }
    if ($path -cne $newExe) {
        if ($destination -ieq $plan.exe -or [IO.Directory]::Exists($destination) -or
            ([IO.File]::Exists($destination) -and -not $installedPaths.Contains($path))) {
            throw "Package would overwrite an unrelated item: $destination"
        }
    }
}

function Open-ExclusiveGuard([string]$path) {
    Assert-PlainPath $path
    return [IO.FileStream]::new($path, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::Write,
        [IO.FileShare]::None, 1, [IO.FileOptions]::DeleteOnClose)
}

function Expand-Release {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [void][IO.Directory]::CreateDirectory($payload)
    $archive = [IO.Compression.ZipFile]::OpenRead((Join-Path $stageDir 'package.zip'))
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    try {
        if ($archive.Entries.Count -gt 20000) { throw 'Too many ZIP entries' }
        Set-PackageExecutable @($archive.Entries | ForEach-Object FullName)
        $total = [long]0
        $buffer = [byte[]]::new(65536)
        foreach ($entry in $archive.Entries) {
            $path = $entry.FullName
            Assert-ReleasePath $path
            if (-not $seen.Add($path)) { throw "Duplicate ZIP entry: $path" }
            if ($entry.Length -lt 0 -or ($total + $entry.Length) -gt 2GB -or
                ($path -ceq 'manifest.json' -and $entry.Length -gt 8MB)) {
                throw 'Unpacked release exceeds its size limit'
            }
            $destination = Join-Path $payload $path
            $payloadRoot = [IO.Path]::GetFullPath($payload).TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
            $fullDestination = [IO.Path]::GetFullPath($destination)
            if (-not $fullDestination.StartsWith($payloadRoot, [StringComparison]::OrdinalIgnoreCase)) {
                throw "ZIP entry escapes staging directory: $path"
            }
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($destination))
            $inStream = $entry.Open()
            try {
                $outStream = [IO.FileStream]::new(
                    $destination,
                    [IO.FileMode]::CreateNew,
                    [IO.FileAccess]::Write,
                    [IO.FileShare]::None
                )
                try {
                    $entryBytes = [long]0
                    while (($read = $inStream.Read($buffer, 0, $buffer.Length)) -gt 0) {
                        $entryBytes += $read
                        $total += $read
                        if ($total -gt 2GB -or
                            ($path -ceq 'manifest.json' -and $entryBytes -gt 8MB) -or
                            $entryBytes -gt $entry.Length) {
                            throw 'Unpacked release exceeds its size limit'
                        }
                        $outStream.Write($buffer, 0, $read)
                    }
                    if ($entryBytes -ne $entry.Length) {
                        throw "ZIP entry size mismatch: $path"
                    }
                } finally { $outStream.Dispose() }
            } finally { $inStream.Dispose() }
        }
    } finally { $archive.Dispose() }
    $manifest = Read-Manifest
    $archiveExe = $newExe
    Set-PackageExecutable @($manifest.files | ForEach-Object path)
    if ($newExe -cne $archiveExe) { throw 'Executable name differs from the manifest' }
    if (-not $seen.Remove('manifest.json')) { throw 'Missing manifest' }
    foreach ($entry in $manifest.files) {
        Assert-ReleasePath $entry.path
        if (-not $seen.Remove($entry.path)) { throw "Missing or duplicate file: $($entry.path)" }
        $file = Get-Item -LiteralPath (Join-Path $payload $entry.path)
        if ($file.Length -ne $entry.bytes -or
            (Get-FastFileSha256 $file.FullName) -ine $entry.sha256) {
            throw "File integrity check failed: $($entry.path)"
        }
        if ($entry.path -ceq $newExe -and $entry.sha256 -ine $manifest.source_exe_sha256) {
            throw 'Executable digest differs from the manifest'
        }
    }
    if ($seen.Count) { throw 'Unlisted files in ZIP' }
    $exe = Join-Path $payload $newExe
    $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($exe))
    try {
        if ($reader.ReadUInt16() -ne 0x5A4D) { throw 'Missing MZ signature' }
        $reader.BaseStream.Position = 0x3c
        $reader.BaseStream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'Expected a Windows x64 executable'
        }
    } finally { $reader.Dispose() }
    if ([Diagnostics.FileVersionInfo]::GetVersionInfo($exe).FileVersion -cne $plan.version) {
        throw 'Executable version differs from the selected release'
    }
    $installedPaths = Read-InstalledPaths
    Assert-Destination 'manifest.json' (Join-Path $install 'manifest.json') $installedPaths
    foreach ($entry in $manifest.files) {
        if ($entry.path -cne $newExe) {
            Assert-Destination $entry.path (Join-Path $install $entry.path) $installedPaths
        }
    }
    # Detect an unwritable installation before closing the app.
    $probe = Join-Path $install ('.batat-write-' + [guid]::NewGuid().ToString('N'))
    $stream = Open-ExclusiveGuard $probe
    $stream.Dispose()
}

function Invoke-FileReplaceWithRetry([string]$source, [string]$destination, [string]$backupPath) {
    for ($attempt = 1; $attempt -le 12; $attempt++) {
        try {
            if ($backupPath -and [IO.File]::Exists($backupPath)) {
                [IO.File]::Delete($backupPath)
            }
            if ($backupPath) {
                [IO.File]::Replace($source, $destination, $backupPath, $true)
            } else {
                [IO.File]::Replace($source, $destination, [NullString]::Value, $true)
            }
            return
        } catch [IO.IOException], [UnauthorizedAccessException] {
            if ($attempt -ge 12) { throw }
            Start-Sleep -Milliseconds 250
        }
    }
}

function Invoke-FileMoveWithRetry([string]$source, [string]$destination) {
    for ($attempt = 1; $attempt -le 12; $attempt++) {
        try {
            [IO.File]::Move($source, $destination)
            return
        } catch [IO.IOException], [UnauthorizedAccessException] {
            if ($attempt -ge 12) { throw }
            Start-Sleep -Milliseconds 250
        }
    }
}

function Invoke-FileDeleteWithRetry([string]$target) {
    for ($attempt = 1; $attempt -le 12; $attempt++) {
        try {
            if ([IO.File]::Exists($target)) {
                [IO.File]::Delete($target)
            }
            return
        } catch [IO.IOException], [UnauthorizedAccessException] {
            if ($attempt -ge 12) { throw }
            Start-Sleep -Milliseconds 250
        }
    }
}

function Start-Quasar {
    $start = [Diagnostics.ProcessStartInfo]::new($plan.exe)
    $start.WorkingDirectory = $install
    $start.UseShellExecute = $false
    if ($plan.portable) { $start.Arguments = '--portable' }
    $started = [Diagnostics.Process]::Start($start)
    try {
        $launchDeadline = [DateTime]::UtcNow.AddMilliseconds(2500)
        while ([DateTime]::UtcNow -lt $launchDeadline) {
            if ($started.WaitForExit(100)) {
                if ($started.ExitCode -ne 0) {
                    throw "QUASAR exited immediately with code $($started.ExitCode)"
                }
                break
            }
            Update-InstallerUi -Force
            try {
                $started.Refresh()
                if ($started.MainWindowHandle -ne [IntPtr]::Zero) {
                    break
                }
            } catch {}
        }
    } finally { $started.Dispose() }
}

function Show-UpdateError([string]$message) {
    Add-Type -AssemblyName System.Windows.Forms
    $owner = [Windows.Forms.Form]::new()
    $owner.TopMost = $true
    $owner.ShowInTaskbar = $false
    $owner.StartPosition = 'CenterScreen'
    try {
        [void][Windows.Forms.MessageBox]::Show($owner, $message, $plan.title, 'OK', 'Error')
    } finally {
        $owner.Dispose()
    }
}

if ($Mode -eq 'Prepare') {
    Write-ProtocolLog "Prepare started: stage='$stageDir' install='$install' exe='$($plan.exe)' version='$($plan.current_version)' -> '$($plan.version)' ps='$($PSVersionTable.PSVersion)'"
    try {
        Assert-PlainPath $install
        Assert-PlainPath $plan.exe
        Expand-Release
        Write-ProtocolLog "Prepare succeeded: newExe='$newExe' payload='$payload'"
        exit 0
    } catch {
        $msg = if ($_.Exception -and $_.Exception.Message) { $_.Exception.Message.Trim() } else { "$_" }
        Write-ProtocolLog "Prepare FAILED: $msg"
        [Console]::Error.WriteLine($msg)
        exit 1
    }
}

$transaction = $null
$lock = $null
$rollbackFailed = $false
$changes = [Collections.Generic.List[object]]::new()
Write-ProtocolLog "Install started: pid=$PID parent_pid=$($plan.pid) stage='$stageDir' install='$install' exe='$($plan.exe)' version='$($plan.current_version)' -> '$($plan.version)' portable=$($plan.portable)"
Initialize-InstallerUi
Update-InstallerUi -stepIndex 0 -percent 2 -detail "PID $($plan.pid)" -Force
try {
    $deadline = [DateTime]::UtcNow.AddSeconds(60)
    $parent = Get-Process -Id $plan.pid -ErrorAction SilentlyContinue
    if ($parent) {
        Write-ProtocolLog "Waiting for parent PID $($plan.pid) to exit..."
        try {
            $parentPath = $null
            try { $parentPath = $parent.Path } catch {}
            if ([string]::IsNullOrEmpty($parentPath) -or $parentPath -ieq $plan.exe) {
                Wait-ProcessExitResponsive $parent $deadline "QUASAR (PID $($plan.pid)) did not exit within 60 seconds"
            }
        } finally { $parent.Dispose() }
        Write-ProtocolLog "Parent PID $($plan.pid) exited."
    }
    $exeName = [IO.Path]::GetFileNameWithoutExtension($plan.exe)
    $siblings = @(Get-Process -Name $exeName -ErrorAction SilentlyContinue)
    foreach ($proc in $siblings) {
        try {
            if ($proc.Id -eq $PID) { continue }
            $procPath = $null
            $accessDenied = $false
            try {
                $procPath = $proc.Path
            } catch [ComponentModel.Win32Exception], [UnauthorizedAccessException] {
                $accessDenied = $true
            } catch {}
            if ($accessDenied) {
                throw "Another elevated QUASAR instance (PID $($proc.Id)) is running and cannot be inspected. Close it before updating."
            }
            if ($procPath -and $procPath -ieq $plan.exe) {
                Wait-ProcessExitResponsive $proc $deadline "Another QUASAR instance (PID $($proc.Id)) did not exit within 60 seconds"
            }
        } finally { $proc.Dispose() }
    }
    Update-InstallerUi -stepIndex 1 -percent 8 -detail 'manifest.json' -Force
    Assert-PlainPath $install
    Assert-PlainPath $plan.exe
    $lockPath = Join-Path $install '.batat-update.lock'
    $lock = Open-ExclusiveGuard $lockPath
    if ([Diagnostics.FileVersionInfo]::GetVersionInfo($plan.exe).FileVersion -cne $plan.current_version) {
        throw 'Installation version changed while preparing update'
    }
    $installedPaths = Read-InstalledPaths
    $manifestPath = Join-Path $payload 'manifest.json'
    Assert-PlainPath $manifestPath
    if (-not $plan.PSObject.Properties['manifest_sha256'] -or [string]::IsNullOrWhiteSpace($plan.manifest_sha256)) {
        throw 'Missing prepared manifest digest in plan'
    }
    if ((Get-FastFileSha256 $manifestPath) -ine $plan.manifest_sha256) {
        throw 'Prepared manifest integrity check failed'
    }
    $manifest = Read-Manifest
    Set-PackageExecutable @($manifest.files | ForEach-Object path)
    $expectedHashes = @{}
    $expectedHashes['manifest.json'] = [string]$plan.manifest_sha256
    $verifyTotal = [Math]::Max(1, @($manifest.files).Count)
    $verifyDone = 0
    foreach ($entry in $manifest.files) {
        Assert-ReleasePath $entry.path
        $payloadFile = Join-Path $payload $entry.path
        Assert-PlainPath $payloadFile
        $item = Get-Item -LiteralPath $payloadFile
        if ($item.Length -ne $entry.bytes -or
            (Get-FastFileSha256 $payloadFile) -ine $entry.sha256) {
            throw "Prepared payload integrity check failed: $($entry.path)"
        }
        if ($entry.path -ceq $newExe -and $entry.sha256 -ine $manifest.source_exe_sha256) {
            throw 'Executable digest differs from the manifest'
        }
        $expectedHashes[$entry.path] = [string]$entry.sha256
        $verifyDone++
        $pct = 8 + [int][Math]::Floor(27.0 * $verifyDone / $verifyTotal)
        Update-InstallerUi -percent $pct -detail "$verifyDone / $verifyTotal"
    }
    Update-InstallerUi -stepIndex 2 -percent 36 -detail '' -Force
    $transaction = Join-Path $install ('.batat-update-' + [guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($transaction)
    $recovery = Join-Path $transaction 'recovery'
    [void][IO.Directory]::CreateDirectory($recovery)
    [IO.File]::Copy($plan.exe, (Join-Path $recovery ([IO.Path]::GetFileName($plan.exe))))
    foreach ($path in $installedPaths) {
        if ($path -match '^[a-zA-Z0-9_.+@ -]+\.dll$' -or $path -ceq 'manifest.json') {
            Assert-ReleasePath $path
            $source = Join-Path $install $path
            Assert-PlainPath $source
            if ([IO.File]::Exists($source)) {
                [IO.File]::Copy($source, (Join-Path $recovery $path))
            }
        }
    }
    $paths = @($manifest.files | ForEach-Object { $_.path } | Where-Object { $_ -cne $newExe })
    $newPathSet = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($p in $paths) { [void]$newPathSet.Add($p) }
    [void]$newPathSet.Add('manifest.json')
    [void]$newPathSet.Add($newExe)
    [void]$newPathSet.Add([IO.Path]::GetFileName($plan.exe))
    foreach ($oldPath in $installedPaths) {
        if (-not $newPathSet.Contains($oldPath)) {
            Assert-ReleasePath $oldPath
            $oldDest = Join-Path $install $oldPath
            Assert-PlainPath $oldDest
            if ([IO.File]::Exists($oldDest)) {
                $backup = Join-Path $transaction ("backup-" + $changes.Count)
                Invoke-FileMoveWithRetry $oldDest $backup
                $changes.Add(@{ Target = $oldDest; Backup = $backup; Existed = $true })
            }
        }
    }
    Update-InstallerUi -stepIndex 3 -percent 42 -detail '' -Force
    # Replace the executable last. Keep the installed filename so existing shortcuts work.
    $installList = @($paths + @('manifest.json', $newExe))
    $installTotal = [Math]::Max(1, $installList.Count)
    $installDone = 0
    foreach ($path in $installList) {
        Assert-ReleasePath $path
        $destination = if ($path -ceq $newExe) { $plan.exe } else { Join-Path $install $path }
        Assert-Destination $path $destination $installedPaths
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($destination))
        $incoming = Join-Path $transaction 'incoming'
        $backup = Join-Path $transaction ("backup-" + $changes.Count)
        $payloadSource = Join-Path $payload $path
        Assert-PlainPath $payloadSource
        [IO.File]::Copy($payloadSource, $incoming, $true)
        if ((Get-FastFileSha256 $incoming) -ine $expectedHashes[$path]) {
            throw "Incoming file integrity check failed: $path"
        }
        $existed = [IO.File]::Exists($destination)
        if ($existed) {
            Invoke-FileReplaceWithRetry $incoming $destination $backup
            $changes.Add(@{ Target = $destination; Backup = $backup; Existed = $true })
        } else {
            Invoke-FileMoveWithRetry $incoming $destination
            $changes.Add(@{ Target = $destination; Backup = $backup; Existed = $false })
        }
        $installDone++
        $pct = 42 + [int][Math]::Floor(53.0 * $installDone / $installTotal)
        Update-InstallerUi -percent $pct -detail "$installDone / $installTotal  ($path)"
    }
    Update-InstallerUi -stepIndex 4 -percent 98 -detail "QUASAR v$($plan.version)" -Force
    Write-ProtocolLog "Replaced $($changes.Count) files cleanly; launching updated QUASAR..."
    Write-ProtocolLog "=== END OF UPDATE PROTOCOL (STATUS=SUCCESS_LAUNCHING) ==="
    Start-Quasar
    Update-InstallerUi -stepIndex 5 -percent 100 -detail "QUASAR v$($plan.version)" -Force
    Close-InstallerUi
} catch {
    $reason = if ($_.Exception -and $_.Exception.Message) { $_.Exception.Message.Trim() } else { "$_" }
    Write-ProtocolLog "Install FAILED: $reason (changes applied=$($changes.Count); starting rollback)"
    $rollbackLabel = Get-UiText 'rollback' 'Installation failed — rolling back changes...'
    Update-InstallerUi -detail $rollbackLabel -barMode 'rollback' -Force
    for ($index = $changes.Count - 1; $index -ge 0; $index--) {
        $change = $changes[$index]
        try {
            if ($change.Existed -and [IO.File]::Exists($change.Target)) {
                if ((Get-FastFileSha256 $change.Backup) -cne (Get-FastFileSha256 $change.Target)) {
                    $discard = Join-Path $transaction ("rollback-discard-" + $index)
                    Invoke-FileReplaceWithRetry $change.Backup $change.Target $discard
                }
            } elseif ($change.Existed) {
                Invoke-FileMoveWithRetry $change.Backup $change.Target
            } else {
                Invoke-FileDeleteWithRetry $change.Target
            }
        } catch {
            $rollbackFailed = $true
            Write-ProtocolLog "Rollback error for '$($change.Target)': $($_.Exception.Message)"
        }
        Update-InstallerUi -detail "$rollbackLabel ($($changes.Count - $index)/$($changes.Count))"
    }
    Write-ProtocolLog "Rollback complete (rollbackFailed=$rollbackFailed)."
    Write-ProtocolLog "=== END OF UPDATE PROTOCOL (STATUS=FAILED) ==="
    Close-InstallerUi
    # A second updater may own this installation. Leave its restart to it.
    if ($lock -and -not $rollbackFailed) {
        try { Start-Quasar } catch {}
    }
    if ($rollbackFailed) {
        $msg = $plan.rollback_error + [Environment]::NewLine + $transaction
        if ($reason) { $msg += [Environment]::NewLine + [Environment]::NewLine + $reason }
        Show-UpdateError $msg
    } else {
        $msg = $plan.error
        if ($reason) { $msg += [Environment]::NewLine + [Environment]::NewLine + $reason }
        Show-UpdateError $msg
    }
    exit 1
} finally {
    Close-InstallerUi
    if ($script:sha256Engine) { $script:sha256Engine.Dispose() }
    if ($transaction -and -not $rollbackFailed) {
        for ($cleanAttempt = 1; $cleanAttempt -le 8; $cleanAttempt++) {
            Remove-Item -LiteralPath $transaction -Recurse -Force -ErrorAction SilentlyContinue
            if (-not [IO.Directory]::Exists($transaction)) { break }
            Start-Sleep -Milliseconds 250
        }
    }
    if ($lock) { $lock.Dispose() }
    Set-Location -LiteralPath ([IO.Path]::GetTempPath())
    [Environment]::CurrentDirectory = (Get-Location).Path
    Remove-Item -LiteralPath $stageDir -Recurse -Force -ErrorAction SilentlyContinue
}
