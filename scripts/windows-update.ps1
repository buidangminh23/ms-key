$ErrorActionPreference = 'Stop'
$targetDir = Split-Path -LiteralPath $targetExe
$backup = Join-Path $stage 'previous.exe'
$uninstaller = Join-Path $targetDir 'Uninstall.exe'
$oldUninstaller = Join-Path $stage 'previous-uninstaller.exe'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MSKey'
$oldVersion = $null
$runningChild = $null
$parentExited = $false
$changed = $false
$pinned = New-Object Collections.ArrayList

try {
    Add-Type -Namespace MSKeyUpdate -Name WindowProbe -MemberDefinition @'
        [System.Runtime.InteropServices.DllImport("user32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
        private static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string className, string title);
        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern uint GetWindowThreadProcessId(IntPtr window, out uint processId);
        [System.Runtime.InteropServices.DllImport("user32.dll", EntryPoint = "SendMessageTimeoutW")]
        private static extern IntPtr SendMessageTimeout(IntPtr window, uint message, UIntPtr wParam,
            IntPtr lParam, uint flags, uint timeout, out UIntPtr result);

        public static bool Responds(uint processId) {
            IntPtr window = IntPtr.Zero;
            while ((window = FindWindowEx(IntPtr.Zero, window, "MSKeyMainWindow", null)) != IntPtr.Zero) {
                uint owner;
                GetWindowThreadProcessId(window, out owner);
                if (owner == processId) {
                    const uint WM_NULL = 0, SMTO_ABORTIFHUNG = 2, SMTO_ERRORONEXIT = 32;
                    UIntPtr result;
                    return SendMessageTimeout(window, WM_NULL, UIntPtr.Zero, IntPtr.Zero,
                        SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT, 250, out result) != IntPtr.Zero;
                }
            }
            return false;
        }
'@
    $parent = Get-Process -Id $parentId -ErrorAction SilentlyContinue
    $streamSha256 = {
        param($stream)
        $sha = [Security.Cryptography.SHA256]::Create()
        try { [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '') } finally { $sha.Dispose() }
    }
    $pin = {
        param($path)
        $stream = [IO.File]::Open($path, 'Open', 'Read', 'Read')
        [void]$pinned.Add($stream)
        $stream
    }
    $fileSha256 = {
        param($path)
        $stream = [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite, Delete')
        try { & $streamSha256 $stream } finally { $stream.Dispose() }
    }
    $unpin = {
        foreach ($stream in $pinned) { $stream.Dispose() }
        $pinned.Clear()
    }
    $replaceTarget = {
        param($source)
        $timer = [Diagnostics.Stopwatch]::StartNew()
        while ($true) {
            try { Copy-Item -LiteralPath $source -Destination $targetExe -Force; return }
            catch { if ($timer.ElapsedMilliseconds -ge 10000) { throw } }
            Start-Sleep -Milliseconds 250
        }
    }
    $packageStream = & $pin $package
    if ($packageSha256 -and (& $streamSha256 $packageStream) -ne $packageSha256) {
        throw 'The update package changed after it was verified.'
    }
    $probe = Join-Path $targetDir ('mskey-update-' + [guid]::NewGuid() + '.tmp')
    try { [IO.File]::Create($probe, 1, 'DeleteOnClose').Dispose() }
    catch { throw "MS Key cannot be updated in this folder: $($_.Exception.Message)" }
    Copy-Item -LiteralPath $targetExe -Destination $backup
    $backupSha256 = & $streamSha256 (& $pin $backup)
    if ($isInstaller) {
        if (Test-Path -LiteralPath $uninstaller) {
            Copy-Item -LiteralPath $uninstaller -Destination $oldUninstaller
        }
        $oldVersion = (Get-ItemProperty -LiteralPath $uninstallKey -ErrorAction SilentlyContinue).DisplayVersion
    } else {
        $unpacked = Join-Path $stage 'unpacked'
        Expand-Archive -LiteralPath $package -DestinationPath $unpacked
        $newExe = Join-Path $unpacked 'MSKey.exe'
        if (!(Test-Path -LiteralPath $newExe -PathType Leaf)) { throw 'MSKey.exe missing from the archive.' }
        $newExeSha256 = & $streamSha256 (& $pin $newExe)
        Add-Type -AssemblyName System.IO.Compression
        $packageStream.Position = 0
        $archive = New-Object IO.Compression.ZipArchive($packageStream, [IO.Compression.ZipArchiveMode]::Read, $true)
        try {
            $entryStream = $archive.GetEntry('MSKey.exe').Open()
            try { $entrySha256 = & $streamSha256 $entryStream } finally { $entryStream.Dispose() }
        } finally { $archive.Dispose() }
        if ($newExeSha256 -ne $entrySha256) { throw 'The update package changed after it was verified.' }
    }
    [IO.File]::WriteAllText((Join-Path $stage 'ready'), 'ready')
    if ($parent -and !$parent.WaitForExit(30000)) { throw 'The previous MS Key process did not exit.' }
    $parentExited = $true
    $changed = $true
    if ($isInstaller) {
        $runningChild = Start-Process -FilePath $package -ArgumentList ('/S /NOLAUNCH /D=' + $targetDir) -PassThru
        $null = $runningChild.Handle
        if (!$runningChild.WaitForExit(120000)) { throw 'The installer timed out.' }
        if ($runningChild.ExitCode -ne 0) { throw "Installer exit code $($runningChild.ExitCode)." }
        if ((& $fileSha256 $targetExe) -eq $backupSha256) { throw 'The installer did not replace MSKey.exe.' }
    } else {
        & $replaceTarget $newExe
        foreach ($name in 'LICENSE.txt','THIRD-PARTY-NOTICES.txt') {
            $file = Join-Path $unpacked $name
            if (Test-Path -LiteralPath $file) { Copy-Item -LiteralPath $file -Destination $targetDir -Force }
        }
    }
    $runningChild = Start-Process -FilePath $targetExe -ArgumentList '--show --no-relaunch' -PassThru
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        if ($runningChild.HasExited) { throw 'The updated app exited during startup.' }
        if ([MSKeyUpdate.WindowProbe]::Responds($runningChild.Id) -and !$runningChild.WaitForExit(500) -and
            [MSKeyUpdate.WindowProbe]::Responds($runningChild.Id)) { break }
        if ($deadline.ElapsedMilliseconds -ge 20000) { throw 'The updated app window did not respond before the startup deadline.' }
        Start-Sleep -Milliseconds 100
    }
} catch {
    $reason = $_.Exception.Message
    $stopped = $true
    try {
        if ($runningChild -and !$runningChild.HasExited) {
            $runningChild.Kill()
            $stopped = $runningChild.WaitForExit(5000)
            if (!$stopped) { throw 'Could not stop the update process safely.' }
        }
        if ($changed) {
            if (!(Test-Path -LiteralPath $targetExe) -or (& $fileSha256 $targetExe) -ne $backupSha256) {
                & $replaceTarget $backup
            }
            if (Test-Path -LiteralPath $oldUninstaller) {
                Copy-Item -LiteralPath $oldUninstaller -Destination $uninstaller -Force
            }
            if ($isInstaller -and $oldVersion) {
                Set-ItemProperty -LiteralPath $uninstallKey -Name DisplayVersion -Value $oldVersion
            }
        }
    } catch { $reason += " Recovery: $($_.Exception.Message)" }
    if ($parentExited -and $stopped) {
        try { Start-Process -FilePath $targetExe -ArgumentList '--show' }
        catch { $reason += " Restart: $($_.Exception.Message)" }
    }
    if ($unpin) { & $unpin }
    [IO.File]::WriteAllText((Join-Path $stage 'update-error.txt'), $reason)
    if ($parentExited) {
        (New-Object -ComObject WScript.Shell).Popup("$reason Run MS Key's update check to retry. Backup: $backup", 20, 'MS Key', 48) | Out-Null
    }
    exit 1
}
& $unpin
if ($runAsAdmin -eq $true) {
    try {
        $handoffLog = Join-Path $env:APPDATA 'MSKey\update-handoff.log'
        $runningChild.Kill()
        if (!$runningChild.WaitForExit(5000)) { throw 'The verified app did not stop for the elevated restart.' }
        $taskExists = $false
        $query = Start-Process -FilePath 'schtasks.exe' -ArgumentList '/Query /TN MSKeyAutoStart' -WindowStyle Hidden -PassThru -Wait
        if ($query.ExitCode -eq 0) { $taskExists = $true }
        $before = @(Get-Process -Name 'MSKey' -ErrorAction SilentlyContinue | ForEach-Object Id)
        if ($taskExists) {
            Start-Process -FilePath 'schtasks.exe' -ArgumentList '/Run /TN MSKeyAutoStart' -WindowStyle Hidden -Wait
        } else {
            Start-Process -FilePath $targetExe -ArgumentList '--show'
        }
        $deadline = [Diagnostics.Stopwatch]::StartNew()
        $started = $null
        while (!$started -and $deadline.ElapsedMilliseconds -lt 20000) {
            Start-Sleep -Milliseconds 250
            $started = Get-Process -Name 'MSKey' -ErrorAction SilentlyContinue |
                Where-Object { $before -notcontains $_.Id } | Select-Object -First 1
            if ($started -and $started.WaitForExit(1000)) { $started = $null }
        }
        if (!$started) { throw 'The elevated MS Key did not start.' }
        [IO.File]::AppendAllText($handoffLog, "$(Get-Date -Format o) elevated handoff ok, task=$taskExists pid=$($started.Id)`r`n")
    } catch {
        [IO.File]::AppendAllText($handoffLog, "$(Get-Date -Format o) elevated handoff failed: $($_.Exception.Message)`r`n")
        if (!(Get-Process -Name 'MSKey' -ErrorAction SilentlyContinue)) {
            Start-Process -FilePath $targetExe -ArgumentList '--show --no-relaunch'
        }
    }
}
Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
