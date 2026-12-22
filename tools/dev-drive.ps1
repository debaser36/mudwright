# Mounts a Dev Drive, Windows' file system for builds (ReFS), at target/: a virtual disk of its
# own on the runner. Used by the Windows CI job; a runner that can't make one builds in a plain
# target/ as usual. The tests' temporary files stay on NTFS, which players have.
# Usage: pwsh tools/dev-drive.ps1
$ErrorActionPreference = 'Stop'
Get-MpPreference | Select-Object DisableRealtimeMonitoring, ExclusionPath | Format-List
Get-Volume | Format-Table DriveLetter, FileSystem, SizeRemaining, Size
$target = Join-Path (Get-Location) 'target'
try {
    New-Item -ItemType Directory -Force -Path $target | Out-Null
    $partition = New-VHD -Path 'C:\dev-drive.vhdx' -SizeBytes 60GB -Dynamic |
        Mount-VHD -Passthru |
        Initialize-Disk -PartitionStyle GPT -Passthru |
        New-Partition -UseMaximumSize
    $partition | Format-Volume -DevDrive -Confirm:$false -Force | Out-Null
    $partition | Add-PartitionAccessPath -AccessPath $target
    Write-Output "a Dev Drive is mounted at $target"
} catch {
    Write-Output "::warning::no Dev Drive, building in a plain target/: $($_.Exception.Message)"
}
