# Reclaim stale per-fingerprint copies of dev-profile binaries and their PDBs.
#
#   pwsh -File tests/scripts/clean-target-copies.ps1
#   pwsh -File tests/scripts/clean-target-copies.ps1 -DryRun
#
# Cargo and nextest leave one hash-named copy of a built binary in
# target/debug/build/<package>/<hash>/out/ per build fingerprint and never
# collect the older ones. On a disk-bound workflow those copies grow without
# bound. For each package the newest fingerprint that has copies is kept, since
# that is the one a current build or test could still reference; older
# fingerprints hold only archival copies. Run this between build sessions, not
# while a build, test or debugger is using the copies. It never touches the
# live artifacts in target/debug/, build-script outputs, or anything outside
# those fingerprint directories.
param(
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$buildRoot = Join-Path $repo 'target\debug\build'
if (-not (Test-Path -LiteralPath $buildRoot)) {
    "No $buildRoot; nothing to clean."
    exit 0
}

$removedFiles = 0
$removedBytes = [long]0
$keptFiles = 0
$packages = 0

foreach ($pkg in Get-ChildItem -LiteralPath $buildRoot -Directory) {
    # Only hash-named fingerprint directories hold these copies.
    $hashDirs = @(Get-ChildItem -LiteralPath $pkg.FullName -Directory |
        Where-Object { $_.Name -match '^[0-9a-f]{16}$' })

    $withCopies = @()
    foreach ($hash in $hashDirs) {
        $out = Join-Path $hash.FullName 'out'
        if (-not (Test-Path -LiteralPath $out)) { continue }
        $pdbs = @(Get-ChildItem -LiteralPath $out -Recurse -File -Filter *.pdb)
        if ($pdbs.Count -gt 0) {
            $withCopies += [pscustomobject]@{
                Dir  = $hash
                Pdbs = $pdbs
                When = $hash.LastWriteTimeUtc
            }
        }
    }
    if ($withCopies.Count -eq 0) { continue }
    $packages++

    $newest = $withCopies | Sort-Object -Property When -Descending | Select-Object -First 1
    $keptFiles += $newest.Pdbs.Count
    foreach ($entry in $withCopies) {
        if ($entry.Dir.FullName -eq $newest.Dir.FullName) { continue }
        foreach ($pdb in $entry.Pdbs) {
            # The copy's executable shares the PDB's base name.
            $exe = Join-Path $pdb.DirectoryName ($pdb.BaseName + '.exe')
            $files = @($pdb)
            if (Test-Path -LiteralPath $exe) { $files += Get-Item -LiteralPath $exe }
            foreach ($file in $files) {
                $removedBytes += $file.Length
                if ($DryRun) {
                    "would remove $($file.FullName)"
                } else {
                    Remove-Item -LiteralPath $file.FullName -Force
                }
                $removedFiles++
            }
        }
    }
}

$mb = [math]::Round($removedBytes / 1MB, 1)
"Cleaned $packages package(s): removed $removedFiles stale copy file(s) ($mb MB); kept $keptFiles newest copy file(s)."
