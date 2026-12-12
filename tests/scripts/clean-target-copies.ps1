# Reclaim stale per-fingerprint copies of built binaries and their PDBs.
#
#   pwsh -File tests/scripts/clean-target-copies.ps1
#   pwsh -File tests/scripts/clean-target-copies.ps1 -DryRun
#
# Cargo and nextest leave one hash-named copy of a built binary in
# target/debug/build/<package>/<hash>/out/ per build fingerprint and never
# collect the older ones. On a disk-bound workflow those copies grow without
# bound. For each package and binary name the newest fingerprint is kept, since
# that is the one a current build or test could still reference; older
# fingerprints hold only archival copies. Build-script executables and the
# PDBs of proc-macro DLLs are not copies and are left alone. In the documented
# gate (`docs/girpr/development.md`, "Build checks and workspace hygiene")
# this runs as the final step, after the gate commands have exited;
# standalone, run it between build sessions, not while a build, test or
# debugger is using the copies. It never touches the live artifacts in
# target/debug/, build-script outputs, or anything outside those fingerprint
# directories.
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
$candidates = @()

foreach ($pkg in Get-ChildItem -LiteralPath $buildRoot -Directory) {
    # Only hash-named fingerprint directories hold these copies.
    $hashDirs = @(Get-ChildItem -LiteralPath $pkg.FullName -Directory |
        Where-Object { $_.Name -match '^[0-9a-f]{16}$' })

    foreach ($hash in $hashDirs) {
        $out = Join-Path $hash.FullName 'out'
        if (-not (Test-Path -LiteralPath $out)) { continue }
        foreach ($pdb in @(Get-ChildItem -LiteralPath $out -Recurse -File -Filter *.pdb)) {
            # Build scripts keep their exe/PDB in out/ too; those are live
            # build outputs, not binary copies. Proc-macro PDBs sit beside a
            # .dll with no matching .exe and are likewise not copies.
            if ($pdb.BaseName -like 'build_script_*') { continue }
            $exePath = Join-Path $pdb.DirectoryName ($pdb.BaseName + '.exe')
            if (-not (Test-Path -LiteralPath $exePath)) { continue }
            $candidates += [pscustomobject]@{
                Package = $pkg.Name
                Name    = $pdb.BaseName
                Hash    = $hash.Name
                Pdb     = $pdb
                Exe     = Get-Item -LiteralPath $exePath
            }
        }
    }
}

foreach ($group in @($candidates | Group-Object -Property Package, Name)) {
    # Sort by the copy's own timestamps, not the fingerprint directory's:
    # out/ can be updated long after the hash directory was created.
    $newest = $group.Group | Sort-Object -Property `
        @{ Expression = { $_.Pdb.LastWriteTimeUtc }; Descending = $true },
        @{ Expression = { $_.Exe.LastWriteTimeUtc }; Descending = $true },
        @{ Expression = { $_.Hash }; Descending = $true } |
        Select-Object -First 1
    $keptFiles += 2
    foreach ($entry in $group.Group) {
        if ($entry.Pdb.FullName -eq $newest.Pdb.FullName) { continue }
        foreach ($file in @($entry.Pdb, $entry.Exe)) {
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

$packages = @($candidates | Select-Object -ExpandProperty Package -Unique).Count
$mb = [math]::Round($removedBytes / 1MB, 1)
"Cleaned $packages package(s): removed $removedFiles stale copy file(s) ($mb MB); kept $keptFiles newest copy file(s)."
