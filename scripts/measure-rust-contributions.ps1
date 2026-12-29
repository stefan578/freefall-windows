[CmdletBinding()]
param(
    [string]$BaseRef = '07f946267b24154658c5506bef07ae13e83a074e',
    [string]$TargetRef = 'HEAD',
    [switch]$Staged,
    [string]$OutputPath
)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $repoRoot
try {
    $diffArgs = @('-c', 'core.quotepath=false', 'diff', '--numstat', '--no-renames')
    if ($Staged) { $diffArgs += '--cached' }
    $diffArgs += $BaseRef
    if (-not $Staged) { $diffArgs += $TargetRef }
    $diffArgs += @('--', '.', ':(exclude)CONTRIBUTIONS.md')
    $rows = @(& git @diffArgs)
    if ($LASTEXITCODE -ne 0) { throw 'Cannot measure the selected Git revisions.' }
    $groups = [ordered]@{}
    foreach ($category in @('Rust source and tests', 'Cargo manifests', 'Lockfile', 'Fixtures', 'Documentation and packaging', 'Binary assets')) {
        $groups[$category] = @{ Files = 0; Added = 0L; Removed = 0L }
    }
    foreach ($row in $rows) {
        $parts = $row -split "`t", 3
        if ($parts.Count -ne 3) { continue }
        $path = $parts[2]
        $category = if ($parts[0] -eq '-') { 'Binary assets' }
            elseif ($path -like '*.rs') { 'Rust source and tests' }
            elseif ($path -like '*Cargo.toml') { 'Cargo manifests' }
            elseif ($path -like '*Cargo.lock') { 'Lockfile' }
            elseif ($path -like '*/fixtures/*.json') { 'Fixtures' }
            else { 'Documentation and packaging' }
        $groups[$category].Files++
        if ($parts[0] -ne '-') {
            $groups[$category].Added += [long]$parts[0]
            $groups[$category].Removed += [long]$parts[1]
        }
    }
    $report = [System.Collections.Generic.List[string]]::new()
    $report.Add('# Port contribution measurements')
    $report.Add('')
    $report.Add('Baseline: `' + $BaseRef + '`. Target: this port snapshot.')
    $report.Add('')
    $report.Add('| Category | Changed files | Added lines | Removed lines |')
    $report.Add('|---|---:|---:|---:|')
    foreach ($category in $groups.Keys) {
        $g = $groups[$category]
        $report.Add("| $category | $($g.Files) | $($g.Added) | $($g.Removed) |")
    }
    $report.Add('')
    $report.Add('Counts come from git diff --numstat --no-renames. Binary files have no line count.')
    $report.Add('Rust counts include code, comments, whitespace, tests and translated pattern tables.')
    $report.Add('Reference fixtures are counted separately. Cargo.lock is generated dependency data.')
    $report.Add('These counts describe the AI-assisted port changes, not personal typing or sole authorship.')
    $report.Add('The report excludes itself to avoid a recursive measurement.')
    $report.Add('')
    $report.Add('Regenerate after a commit:')
    $report.Add('')
    $report.Add('    powershell -NoProfile -File scripts/measure-rust-contributions.ps1 -OutputPath CONTRIBUTIONS.md')
    $report.Add('')
    $report.Add('Collaboration and upstream attribution are recorded in [CONTRIBUTORS.md](CONTRIBUTORS.md).')
    $text = ($report -join "`n") + "`n"
    if ($OutputPath) {
        [System.IO.File]::WriteAllText([System.IO.Path]::GetFullPath($OutputPath), $text, [System.Text.UTF8Encoding]::new($false))
    } else { $text }
} finally { Pop-Location }
