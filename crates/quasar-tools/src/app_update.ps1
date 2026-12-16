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
        'THIRD-PARTY-NOTICES.txt','sbom.cdx.json','codebase.ico') -or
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
        (Get-FileHash -LiteralPath $plan.exe -Algorithm SHA256).Hash -ine $manifest.source_exe_sha256) {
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
            (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash -ine $entry.sha256) {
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
        if ($started.WaitForExit(1500) -and $started.ExitCode -ne 0) {
            throw "QUASAR exited immediately with code $($started.ExitCode)"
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
try {
    $deadline = [DateTime]::UtcNow.AddSeconds(60)
    $parent = Get-Process -Id $plan.pid -ErrorAction SilentlyContinue
    if ($parent) {
        Write-ProtocolLog "Waiting for parent PID $($plan.pid) to exit..."
        try {
            $parentPath = $null
            try { $parentPath = $parent.Path } catch {}
            if ([string]::IsNullOrEmpty($parentPath) -or $parentPath -ieq $plan.exe) {
                $remainingMs = [int][Math]::Max(1, ($deadline - [DateTime]::UtcNow).TotalMilliseconds)
                if (-not $parent.WaitForExit($remainingMs)) { throw "QUASAR (PID $($plan.pid)) did not exit within 60 seconds" }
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
            try { $procPath = $proc.Path } catch {}
            if ($procPath -and $procPath -ieq $plan.exe) {
                $remainingMs = [int][Math]::Max(1, ($deadline - [DateTime]::UtcNow).TotalMilliseconds)
                if (-not $proc.WaitForExit($remainingMs)) {
                    throw "Another QUASAR instance (PID $($proc.Id)) did not exit within 60 seconds"
                }
            }
        } finally { $proc.Dispose() }
    }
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
    if ((Get-FileHash -LiteralPath $manifestPath -Algorithm SHA256).Hash -ine $plan.manifest_sha256) {
        throw 'Prepared manifest integrity check failed'
    }
    $manifest = Read-Manifest
    Set-PackageExecutable @($manifest.files | ForEach-Object path)
    $expectedHashes = @{}
    $expectedHashes['manifest.json'] = [string]$plan.manifest_sha256
    foreach ($entry in $manifest.files) {
        Assert-ReleasePath $entry.path
        $payloadFile = Join-Path $payload $entry.path
        Assert-PlainPath $payloadFile
        $item = Get-Item -LiteralPath $payloadFile
        if ($item.Length -ne $entry.bytes -or
            (Get-FileHash -LiteralPath $payloadFile -Algorithm SHA256).Hash -ine $entry.sha256) {
            throw "Prepared payload integrity check failed: $($entry.path)"
        }
        if ($entry.path -ceq $newExe -and $entry.sha256 -ine $manifest.source_exe_sha256) {
            throw 'Executable digest differs from the manifest'
        }
        $expectedHashes[$entry.path] = [string]$entry.sha256
    }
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
    # Replace the executable last. Keep the installed filename so existing shortcuts work.
    foreach ($path in ($paths + @('manifest.json', $newExe))) {
        Assert-ReleasePath $path
        $destination = if ($path -ceq $newExe) { $plan.exe } else { Join-Path $install $path }
        Assert-Destination $path $destination $installedPaths
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($destination))
        $incoming = Join-Path $transaction 'incoming'
        $backup = Join-Path $transaction ("backup-" + $changes.Count)
        $payloadSource = Join-Path $payload $path
        Assert-PlainPath $payloadSource
        [IO.File]::Copy($payloadSource, $incoming, $true)
        if ((Get-FileHash -LiteralPath $incoming -Algorithm SHA256).Hash -ine $expectedHashes[$path]) {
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
    }
    Write-ProtocolLog "Replaced $($changes.Count) files cleanly; launching updated QUASAR..."
    Write-ProtocolLog "=== END OF UPDATE PROTOCOL (STATUS=SUCCESS_LAUNCHING) ==="
    Start-Quasar
} catch {
    $reason = if ($_.Exception -and $_.Exception.Message) { $_.Exception.Message.Trim() } else { "$_" }
    Write-ProtocolLog "Install FAILED: $reason (changes applied=$($changes.Count); starting rollback)"
    for ($index = $changes.Count - 1; $index -ge 0; $index--) {
        $change = $changes[$index]
        try {
            if ($change.Existed -and [IO.File]::Exists($change.Target)) {
                if ((Get-FileHash -LiteralPath $change.Backup).Hash -cne (Get-FileHash -LiteralPath $change.Target).Hash) {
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
    }
    Write-ProtocolLog "Rollback complete (rollbackFailed=$rollbackFailed)."
    Write-ProtocolLog "=== END OF UPDATE PROTOCOL (STATUS=FAILED) ==="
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
