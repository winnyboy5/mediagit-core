# 02_compat.ps1 - persisted-format gate (J4).
# Fscks the compat fixture at dev-tests/compat-fixture/repo. The fixture is
# regenerated in the same commit as any persisted-format change (see its
# README), by the build that makes the change. A build that can no longer read
# those bytes (a pack/manifest/chunk-delta/LAYOUT/ZP format regression) fails
# fsck here instead of silently breaking existing repositories.
#
# fsck is the enforceable half (it parses every persisted format); the wire/clone
# transfer path is exercised continuously by 06_remote against live repos.
. (Join-Path $PSScriptRoot "lib\common.ps1")
$Phase = "02_compat"

$fixture = Join-Path $QA.RepoRoot "dev-tests\compat-fixture\repo"
Write-QaLog $Phase ("compat fixture = {0}" -f $fixture)

if (-not (Test-Path (Join-Path $fixture ".takewhale"))) {
  Write-QaGate $Phase "compat-fixture-present" $false "missing frozen fixture at $fixture"
  exit 1
}

# Work on a copy so the frozen bytes under version control are never mutated.
$work = Join-Path $QA.Work "compat-fixture-check"
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
New-Item -ItemType Directory -Path $work -Force | Out-Null
Copy-Item -Recurse -Force (Join-Path $fixture "*") $work

# The freeze only means anything if the frozen bytes actually contain each
# persisted format. Assert their presence before trusting a green fsck.
$odb = Join-Path $work ".takewhale\objects\repo"
$have = [ordered]@{
  "LAYOUT-marker" = (Test-Path (Join-Path $odb "LAYOUT"))
  "pack-v3"       = @(Get-ChildItem -Recurse -File -Path (Join-Path $odb "packs") -Filter *.pack -EA SilentlyContinue).Count -gt 0
  "manifest-mgcm" = @(Get-ChildItem -Recurse -File -Path (Join-Path $odb "manifests") -EA SilentlyContinue).Count -gt 0
  "chunk-delta"   = @(Get-ChildItem -Recurse -File -Path (Join-Path $odb "chunk-deltas") -Filter *.meta -EA SilentlyContinue).Count -gt 0
  "zp-delta-large" = (@(Get-ChildItem -Recurse -File -Path (Join-Path $odb "deltas") -Filter *.meta -EA SilentlyContinue | Where-Object { [IO.File]::ReadAllText($_.FullName) -match ':size:\d+' }).Count -gt 0)
  "zp-delta-in-pack" = (@(Get-ChildItem -Recurse -File -Path (Join-Path $odb "packs") -Filter *.pack -EA SilentlyContinue | Where-Object { [regex]::IsMatch([Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($_.FullName)), '(?s)DELTA.{32}ZP') }).Count -gt 0)
}
$missing = @($have.GetEnumerator() | Where-Object { -not $_.Value } | ForEach-Object { $_.Key })
$coverageOk = $missing.Count -eq 0
Write-QaGate $Phase "compat-fixture-covers-formats" $coverageOk `
  ("present=" + (($have.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join " "))

# The gate: a current build must read the frozen bytes clean.
$r = Invoke-TW $work @("fsck") $Phase -TimeoutSec 300
# "integrity" appears in fsck's PERFECT, OK-with-warnings AND FAILED lines
# alike, so the old `PERFECT|integrity` alternation matched unconditionally and
# the gate was really just the exit code -- which tolerates warnings. The point
# of a frozen-format fixture is that a current build reads it CLEAN, so match
# the verdict itself.
$fsckOk = ($r.Exit -eq 0) -and ($r.Out -match "integrity:\s*PERFECT")
Write-QaGate $Phase "compat-fixture-fsck-clean" $fsckOk ("exit=$($r.Exit)")

# Retired protection keys (977e17a4): every protected branch an older binary saved carries
# require_reviews / prevent_force_push. Such a config must still load, and the next save
# must not write the keys back. Edited in the WORK COPY only; the committed fixture is never touched.
$cfgPath = Join-Path $work ".takewhale\config.toml"
$cfgText = [IO.File]::ReadAllText($cfgPath)
$legacyBlock = "[protected_branches]`n[protected_branches.legacy]`nprevent_deletion = true`nrequire_reviews = true`nprevent_force_push = true`n"
$cfgNew = [regex]::Replace($cfgText, '(?m)^\[protected_branches\][ \t]*\r?\n', $legacyBlock, 1)
$injected = ($cfgNew -ne $cfgText) -and ($cfgNew -match "(?m)^require_reviews = true") -and ($cfgNew -match "(?m)^prevent_force_push = true")
[IO.File]::WriteAllText($cfgPath, $cfgNew)
$stOld = Invoke-TW $work @("status") $Phase
$blOld = Invoke-TW $work @("branch", "list") $Phase
# Any config save rewrites the protected table; protecting another branch is the CLI's way in.
$sv = Invoke-TW $work @("branch", "protect", "compat-other") $Phase
$after = [IO.File]::ReadAllText($cfgPath)
$keysGone = ($after -notmatch "require_reviews") -and ($after -notmatch "prevent_force_push")
$kept = ($after -match "\[protected_branches\.legacy\]") -and ($after -match "(?m)^prevent_deletion = true")
$stNew = Invoke-TW $work @("status") $Phase
$blNew = Invoke-TW $work @("branch", "list") $Phase
$legacyOk = $injected -and ($stOld.Exit -eq 0) -and ($blOld.Exit -eq 0) -and ($sv.Exit -eq 0) -and $keysGone -and $kept -and ($stNew.Exit -eq 0) -and ($blNew.Exit -eq 0)
Write-QaGate $Phase "compat-legacy-protection-keys" $legacyOk ("keys-injected=$injected$(if (-not $injected) { ' no-table-found' }) status-exit=$($stOld.Exit) branch-list-exit=$($blOld.Exit) save-exit=$($sv.Exit) keys-not-written-back=$keysGone entry-kept=$kept status-after=$($stNew.Exit) branch-list-after=$($blNew.Exit)")

# work/ scratch: the fixture copy this phase made.
Invoke-QaTeardown $Phase @("compat-fixture-check*")

Exit-QaPhase $Phase
