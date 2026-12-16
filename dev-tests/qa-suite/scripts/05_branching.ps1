# Phase 5 - data-loss regression pack. ASCII-only, PS 5.1 compatible.
# Consolidates the 41 repro scripts in dev-tests\standalone-deep-v11\repros\BUG-*.ps1 into
# ~20 regression checks (one per distinct failure mode / fixed bug cluster) plus a generic
# op matrix. Every check: fresh sandbox, deterministic binary fixture(s), op sequence,
# gate = pre/post SHA256 of every touched file + fsck clean.
#
# Usage: powershell -File 05_branching.ps1 [-Only <substring>]
#   -Only filters check/matrix ids by substring match (e.g. -Only CHK05, -Only rebase).
param(
  [string]$Only = ""
)

. (Join-Path $PSScriptRoot "lib\common.ps1")
. (Join-Path $PSScriptRoot "lib\remote.ps1")

$Phase = "05_branching"
$env:TAKEWHALE_AUTHOR_NAME = "QA-Suite"
$env:TAKEWHALE_AUTHOR_EMAIL = "qa-suite@takewhale.local"

$TSV = Join-Path $QA.Logs "branching_results.tsv"
$script:AllPass = $true

function ShouldRun([string]$Id) {
  if (-not $Only) { return $true }
  return $Id -like "*$Only*"
}

# Records one row (check, op, pass, detail) and mirrors it into the shared gates.tsv.
# $Pass may be $true/$false, or the string "SKIP" for an environment that isn't available
# (e.g. no local server) - SKIP does not fail the phase.
function Rec([string]$Check, [string]$Op, $Pass, [string]$Detail) {
  Write-QaRow $TSV @("check", "op", "pass", "detail") @($Check, $Op, $Pass, $Detail)
  $tag = if ("$Pass" -eq "SKIP") { "SKIP" } elseif ($Pass) { "PASS" } else { "FAIL" }
  Write-QaLog $Phase ("{0} :: {1} -> {2}  {3}" -f $Check, $Op, $tag, $Detail)
  Write-QaGate $Phase $Check $Pass $Detail
  if ($tag -eq "FAIL") { $script:AllPass = $false }
}

# Deterministic random-byte binary fixture (seeded, so re-runs are reproducible).
function New-QaBinaryFixture([string]$Path, [int]$SizeMB = 2, [int]$Seed = 1) {
  $parent = Split-Path -Parent $Path
  if ($parent -and -not (Test-Path $parent)) { New-Item -ItemType Directory -Path $parent -Force | Out-Null }
  $rnd = New-Object System.Random($Seed)
  $bytes = New-Object byte[] ($SizeMB * 1MB)
  $rnd.NextBytes($bytes)
  [IO.File]::WriteAllBytes($Path, $bytes)
}

# Write a binary fixture at $Repo\$RelPath, add + commit it.
function New-QaCommit([string]$Repo, [string]$RelPath, [string]$Msg, [int]$SizeMB = 2, [int]$Seed = 1) {
  New-QaBinaryFixture (Join-Path $Repo $RelPath) $SizeMB $Seed
  Invoke-MG $Repo @("add", $RelPath) $Phase | Out-Null
  Invoke-MG $Repo @("commit", "-m", $Msg) $Phase | Out-Null
}

function Sw([string]$Repo, [string]$Branch, [string[]]$ExtraArgs = @()) {
  return Invoke-MG $Repo (@("branch", "switch", $Branch) + $ExtraArgs) $Phase
}

function Br([string]$Repo, [string]$Name) {
  Invoke-MG $Repo @("branch", "create", $Name) $Phase | Out-Null
}

function Test-QaFsckClean([string]$Repo) {
  $r = Invoke-MG $Repo @("fsck") $Phase
  $bad = ($r.Out -match "(?i)corrupt|missing|error|failed") -or ($r.Exit -ne 0)
  return -not $bad
}

function Get-QaHashOrNull([string]$Path) {
  if (Test-Path $Path) { return Get-QaHash $Path } else { return $null }
}

# ============================================================================
# CHK01/02 - Replay engine (rebase tree-snapshot reconstruction)
# Source: BUG-GD-4 (rebase drops base-branch files), BUG-CLI-B4 (rebase skips conflict detection)
# ============================================================================
function Check-01-RebaseKeepsBaseFiles {
  $id = "CHK01-rebase-keeps-base-files"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c01-rebase-keep" $Phase
  New-QaCommit $repo "base.bin" "base" 2 101
  Br $repo "feature"; Sw $repo "feature" | Out-Null
  New-QaCommit $repo "feature.bin" "add feature.bin" 2 102
  # Capture feature.bin's hash while still on the feature branch - it does not
  # exist in main's working tree, so reading it after "Sw main" below would
  # error out (empty hash) and always fail the post-rebase comparison.
  $featHash = Get-QaHash (Join-Path $repo "feature.bin")
  Sw $repo "main" | Out-Null
  New-QaCommit $repo "mainfile.bin" "add mainfile.bin on main" 2 103
  $mainHash = Get-QaHash (Join-Path $repo "mainfile.bin")
  Sw $repo "feature" | Out-Null
  $r = Invoke-MG $repo @("rebase", "main") $Phase
  $mainOk = (Get-QaHashOrNull (Join-Path $repo "mainfile.bin")) -eq $mainHash
  $featOk = (Get-QaHashOrNull (Join-Path $repo "feature.bin")) -eq $featHash
  $fsckOk = Test-QaFsckClean $repo
  $pass = ($r.Exit -eq 0) -and $mainOk -and $featOk -and $fsckOk
  Rec $id "rebase" $pass "exit=$($r.Exit) mainfile-hash-ok=$mainOk feature-hash-ok=$featOk fsck=$fsckOk"
}

function Check-02-RebaseConflictDetected {
  $id = "CHK02-rebase-conflict-detected"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c02-rebase-conflict" $Phase
  New-QaCommit $repo "f.bin" "base" 2 201
  Br $repo "topic"
  New-QaCommit $repo "f.bin" "main edits f" 2 202
  Sw $repo "topic" -ExtraArgs @("-f") | Out-Null
  New-QaCommit $repo "f.bin" "topic edits f" 2 203
  $r = Invoke-MG $repo @("rebase", "main") $Phase
  # AND, not OR. This check exists because rebase once skipped conflict
  # detection entirely (BUG-CLI-B4); with OR, a rebase that panics for any
  # unrelated reason also reads as "conflict correctly detected", which is the
  # same blind spot wearing the opposite mask. Nothing else backstops this one.
  $conflictSignaled = ($r.Exit -ne 0) -and ($r.Out -match "(?i)conflict")
  Rec $id "rebase" $conflictSignaled "exit=$($r.Exit) out-tail=$(($r.Out -split "`n" | Select-Object -Last 1))"
}

# ============================================================================
# CHK03/04 - Replay engine (cherry-pick tree reconstruction + conflict content)
# Source: BUG-GD-5 (cherry-pick deletes unrelated tracked files), BUG-CLI-B5 (conflict
# markers contain Oid(...) placeholders instead of real content)
# ============================================================================
function Check-03-CherryPickKeepsUnrelatedFiles {
  $id = "CHK03-cherrypick-keeps-unrelated-files"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c03-cp-keep" $Phase
  New-QaCommit $repo "a.bin" "base a" 2 301
  Invoke-MG $repo @("add", ".") $Phase | Out-Null
  New-QaBinaryFixture (Join-Path $repo "b.bin") 2 302
  Invoke-MG $repo @("add", "b.bin") $Phase | Out-Null
  Invoke-MG $repo @("commit", "-m", "base: a and b") $Phase | Out-Null
  $aHash = Get-QaHash (Join-Path $repo "a.bin")
  $bHash = Get-QaHash (Join-Path $repo "b.bin")
  Br $repo "picks"; Sw $repo "picks" | Out-Null
  New-QaCommit $repo "c.bin" "add c.bin" 2 303
  $cHash = Get-QaHash (Join-Path $repo "c.bin")
  $cp = (Invoke-MG $repo @("log", "--oneline", "-n", "1") $Phase).Out.Trim().Split(" ")[0]
  Sw $repo "main" | Out-Null
  $r = Invoke-MG $repo @("cherry-pick", $cp) $Phase
  $ok = ((Get-QaHashOrNull (Join-Path $repo "a.bin")) -eq $aHash) -and
        ((Get-QaHashOrNull (Join-Path $repo "b.bin")) -eq $bHash) -and
        ((Get-QaHashOrNull (Join-Path $repo "c.bin")) -eq $cHash)
  $fsckOk = Test-QaFsckClean $repo
  $pass = ($r.Exit -eq 0) -and $ok -and $fsckOk
  Rec $id "cherry-pick" $pass "exit=$($r.Exit) a+b+c-hashes-ok=$ok fsck=$fsckOk"
}

function Check-04-CherryPickConflictRealContent {
  $id = "CHK04-cherrypick-conflict-real-content"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c04-cp-conflict" $Phase
  "base" | Set-Content (Join-Path $repo "f.txt")
  Invoke-MG $repo @("add", "f.txt") $Phase | Out-Null
  Invoke-MG $repo @("commit", "-m", "base") $Phase | Out-Null
  Br $repo "topic"
  "ours" | Set-Content (Join-Path $repo "f.txt")
  Invoke-MG $repo @("add", "f.txt") $Phase | Out-Null
  Invoke-MG $repo @("commit", "-m", "ours") $Phase | Out-Null
  Sw $repo "topic" -ExtraArgs @("-f") | Out-Null
  "theirs" | Set-Content (Join-Path $repo "f.txt")
  Invoke-MG $repo @("add", "f.txt") $Phase | Out-Null
  Invoke-MG $repo @("commit", "-m", "theirs") $Phase | Out-Null
  $theirs = ((Invoke-MG $repo @("log", "--oneline", "-n", "1") $Phase).Out.Trim() -split " ")[0]
  Sw $repo "main" -ExtraArgs @("-f") | Out-Null
  Invoke-MG $repo @("cherry-pick", $theirs) $Phase | Out-Null
  $content = Get-Content (Join-Path $repo "f.txt") -Raw
  # Arming proof first. The real assertion is "conflict markers contain the file
  # content, not `Oid(...)` placeholders" (BUG-CLI-B5, a data-corruption class).
  # Checking only for the absence of "Oid(" passed when the cherry-pick failed
  # outright and left f.txt at its pre-attempt content -- no markers, no
  # placeholders, no conflict, green. Require the markers to exist before
  # judging what is inside them.
  $hasMarkers = ($content -match "<<<<<<<")
  $noPlaceholder = ($content -notmatch "Oid\(")
  $pass = $hasMarkers -and $noPlaceholder
  Rec $id "cherry-pick-conflict" $pass `
    "conflict-markers-present=$hasMarkers oid-placeholder-in-markers=$(-not $noPlaceholder)"
}

# ============================================================================
# CHK05/06 - pull -r local-commit drop / symbolic-HEAD resolve
# Source: BUG-RM-1 (pull -r drops local divergent commit + file), CHECK-ff-only-pull-r
# (regression guard: pull -r with no divergence must still fast-forward)
# Uses Start-QaServer -Backend local (filesystem backend) so this needs no cloud/MinIO.
# ============================================================================
function Check-05-PullRebaseKeepsLocalCommit {
  $id = "CHK05-pull-rebase-keeps-local-commit"
  if (-not (ShouldRun $id)) { return }
  $srv = $null
  try {
    $srv = Start-QaServer -Backend "local" -Phase $Phase
    $src = New-SandboxRepo "c05-src" $Phase
    New-QaCommit $src "base.bin" "c1 base" 2 501
    Invoke-MG $src @("remote", "add", "origin", $srv.Url) $Phase | Out-Null
    Invoke-MG $src @("push", "origin") $Phase | Out-Null

    $clone = Join-Path $QA.Work "c05-clone"
    if (Test-Path $clone) { Remove-Item -Recurse -Force $clone }
    Invoke-MG $null @("clone", $srv.Url, $clone) $Phase | Out-Null
    New-QaBinaryFixture (Join-Path $clone "local-note.bin") 1 502
    Invoke-MG $clone @("add", "local-note.bin") $Phase | Out-Null
    Invoke-MG $clone @("commit", "-m", "LOCAL-DIVERGENT") $Phase | Out-Null
    $localHash = Get-QaHash (Join-Path $clone "local-note.bin")

    New-QaCommit $src "base2.bin" "c2 remote side" 2 503
    Invoke-MG $src @("push", "origin") $Phase | Out-Null

    $r = Invoke-MG $clone @("pull", "-r") $Phase
    $log = (Invoke-MG $clone @("log") $Phase).Out
    $commitKept = $log -match "LOCAL-DIVERGENT"
    $fileOk = (Get-QaHashOrNull (Join-Path $clone "local-note.bin")) -eq $localHash
    $pass = ($r.Exit -eq 0) -and $commitKept -and $fileOk
    Rec $id "pull -r" $pass "exit=$($r.Exit) commit-kept=$commitKept file-hash-ok=$fileOk"
  } catch {
    if ("$_" -match "^SKIP:") { Rec $id "pull -r" "SKIP" "$_" } else { Rec $id "pull -r" $false "unexpected error: $_" }
  } finally { Stop-QaServer $srv }
}

function Check-06-PullRebaseFastForwardClean {
  $id = "CHK06-pull-rebase-fastforward-clean"
  if (-not (ShouldRun $id)) { return }
  $srv = $null
  try {
    $srv = Start-QaServer -Backend "local" -Phase $Phase
    $src = New-SandboxRepo "c06-src" $Phase
    New-QaCommit $src "base.bin" "c1 base" 2 601
    Invoke-MG $src @("remote", "add", "origin", $srv.Url) $Phase | Out-Null
    Invoke-MG $src @("push", "origin") $Phase | Out-Null

    $clone = Join-Path $QA.Work "c06-clone"
    if (Test-Path $clone) { Remove-Item -Recurse -Force $clone }
    Invoke-MG $null @("clone", $srv.Url, $clone) $Phase | Out-Null

    New-QaCommit $src "base2.bin" "c2 remote side" 2 602
    Invoke-MG $src @("push", "origin") $Phase | Out-Null
    $remoteHash = Get-QaHash (Join-Path $src "base2.bin")

    $r = Invoke-MG $clone @("pull", "-r") $Phase
    $fileOk = (Get-QaHashOrNull (Join-Path $clone "base2.bin")) -eq $remoteHash
    $pass = ($r.Exit -eq 0) -and $fileOk
    Rec $id "pull -r (no divergence)" $pass "exit=$($r.Exit) file-hash-ok=$fileOk"
  } catch {
    if ("$_" -match "^SKIP:") { Rec $id "pull -r" "SKIP" "$_" } else { Rec $id "pull -r" $false "unexpected error: $_" }
  } finally { Stop-QaServer $srv }
}

# ============================================================================
# CHK07 - merge-conflict binary handling: no text markers injected into binary
# Source: BUG-DES-1, BUG-GD-6
# ============================================================================
function Check-07-MergeConflictBinaryNoMarkers {
  $id = "CHK07-merge-conflict-binary-no-markers"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c07-merge-binary" $Phase
  New-QaCommit $repo "seed.bin" "base" 1 700
  Br $repo "a"; Sw $repo "a" | Out-Null
  New-QaCommit $repo "art.bin" "a edit" 2 701
  Sw $repo "main" | Out-Null
  Br $repo "b"; Sw $repo "b" | Out-Null
  New-QaCommit $repo "art.bin" "b edit" 2 702
  $bHash = Get-QaHash (Join-Path $repo "art.bin")
  $sizeBefore = (Get-Item (Join-Path $repo "art.bin")).Length
  Invoke-MG $repo @("merge", "a") $Phase | Out-Null
  $bytes = [IO.File]::ReadAllBytes((Join-Path $repo "art.bin"))
  $head12 = [Text.Encoding]::ASCII.GetString($bytes[0..([Math]::Min(11, $bytes.Length - 1))])
  $noMarkers = -not $head12.StartsWith("<<<<<<<")
  $sizeSane = $bytes.Length -le ($sizeBefore * 1.05)
  Invoke-MG $repo @("merge", "--abort", "a") $Phase | Out-Null
  $restoredOk = (Get-QaHashOrNull (Join-Path $repo "art.bin")) -eq $bHash
  $pass = $noMarkers -and $sizeSane -and $restoredOk
  Rec $id "merge (binary conflict)" $pass "no-text-markers=$noMarkers size-sane=$sizeSane restored-after-abort=$restoredOk"
}

# ============================================================================
# CHK08/09 - phantom index after merge --abort
# Source: BUG-DES-2 (worktree not restored; phantom staged index survives reset --hard;
# real deletions invisible while phantom index active)
# ============================================================================
function Check-08-MergeAbortRestoresWorktree {
  $id = "CHK08-merge-abort-restores-worktree"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c08-abort-restore" $Phase
  New-QaCommit $repo "seed.bin" "base" 1 800
  Br $repo "a"; Sw $repo "a" | Out-Null
  New-QaCommit $repo "art.bin" "a edit" 2 801
  Sw $repo "main" | Out-Null
  Br $repo "b"; Sw $repo "b" | Out-Null
  New-QaCommit $repo "art.bin" "b edit" 2 802
  $preHash = Get-QaHash (Join-Path $repo "art.bin")
  Invoke-MG $repo @("merge", "a") $Phase | Out-Null
  Invoke-MG $repo @("merge", "--abort", "a") $Phase | Out-Null
  $pass = (Get-QaHashOrNull (Join-Path $repo "art.bin")) -eq $preHash
  Rec $id "merge --abort" $pass "worktree-restored=$pass"
}

function Check-09-MergeAbortClearsPhantomIndex {
  $id = "CHK09-merge-abort-clears-phantom-index"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c09-phantom" $Phase
  New-QaCommit $repo "seed.bin" "base" 1 900
  Br $repo "a"; Sw $repo "a" | Out-Null
  New-QaCommit $repo "art.bin" "a edit" 2 901
  Sw $repo "main" | Out-Null
  Br $repo "b"; Sw $repo "b" | Out-Null
  New-QaCommit $repo "art.bin" "b edit" 2 902
  Invoke-MG $repo @("merge", "a") $Phase | Out-Null
  Invoke-MG $repo @("merge", "--abort", "a") $Phase | Out-Null
  Invoke-MG $repo @("reset", "--hard", "HEAD") $Phase | Out-Null
  Remove-Item (Join-Path $repo "art.bin") -Force
  $statusOut = (Invoke-MG $repo @("status") $Phase).Out
  $noPhantomNewFile = $statusOut -notmatch "(?i)new file"
  $deletionShown = $statusOut -match "(?i)deleted"
  $pass = $noPhantomNewFile -and $deletionShown
  Rec $id "merge --abort; reset --hard; delete" $pass "no-phantom-staging=$noPhantomNewFile real-deletion-visible=$deletionShown"
}

# ============================================================================
# CHK10 - conflicted merge can be completed via --continue-merge
# Source: BUG-CLI-B3, BUG-DES-4 ("Cannot update symbolic reference: HEAD")
# ============================================================================
function Check-10-MergeContinueCompletes {
  $id = "CHK10-merge-continue-completes"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c10-merge-continue" $Phase
  New-QaCommit $repo "f.bin" "base" 1 1000
  Br $repo "other"
  New-QaCommit $repo "f.bin" "ours" 1 1001
  Sw $repo "other" -ExtraArgs @("-f") | Out-Null
  New-QaCommit $repo "f.bin" "theirs" 1 1002
  Sw $repo "main" -ExtraArgs @("-f") | Out-Null
  Invoke-MG $repo @("merge", "other") $Phase | Out-Null
  New-QaBinaryFixture (Join-Path $repo "f.bin") 1 1003
  Invoke-MG $repo @("add", "f.bin") $Phase | Out-Null
  $r = Invoke-MG $repo @("merge", "--continue") $Phase
  $log = (Invoke-MG $repo @("log", "--oneline", "-n", "1") $Phase).Out
  $pass = ($r.Exit -eq 0) -and ($log.Trim().Length -gt 0)
  Rec $id "merge --continue-merge" $pass "exit=$($r.Exit)"
}

# ============================================================================
# CHK11/12 - branch switch dirty-tree guard
# Source: BUG-CLI-B1 (switch without -f silently overwrites uncommitted changes)
# ============================================================================
function Check-11-SwitchRefusesDirtyTree {
  $id = "CHK11-switch-refuses-dirty-tree"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c11-switch-refuse" $Phase
  New-QaCommit $repo "f.bin" "c1" 1 1100
  Br $repo "feature"
  New-QaCommit $repo "f.bin" "c2 main edits f" 1 1101
  $precious = New-Object byte[] (512KB)
  (New-Object System.Random(1102)).NextBytes($precious)
  [IO.File]::WriteAllBytes((Join-Path $repo "f.bin"), $precious)
  $preciousHash = (Get-FileHash -Algorithm SHA256 -InputStream ([IO.MemoryStream]::new($precious))).Hash
  $r = Invoke-MG $repo @("branch", "switch", "feature") $Phase
  $stillPrecious = (Get-QaHashOrNull (Join-Path $repo "f.bin")) -eq $preciousHash
  $pass = $stillPrecious -or ($r.Exit -ne 0)
  Rec $id "branch switch (no -f, dirty tree)" $pass "exit=$($r.Exit) uncommitted-work-preserved=$stillPrecious"
}

function Check-12-SwitchForceOverwritesCleanly {
  $id = "CHK12-switch-force-overwrites-cleanly"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c12-switch-force" $Phase
  New-QaCommit $repo "f.bin" "c1" 1 1200
  Br $repo "feature"
  New-QaCommit $repo "f.bin" "c2 main edits f" 1 1201
  $mainHash = Get-QaHash (Join-Path $repo "f.bin")
  "dirty" | Add-Content (Join-Path $repo "f.bin")
  $r = Invoke-MG $repo @("branch", "switch", "feature", "-f") $Phase
  $featHash = Get-QaHash (Join-Path $repo "f.bin")
  Sw $repo "main" -ExtraArgs @("-f") | Out-Null
  $backToMainOk = (Get-QaHashOrNull (Join-Path $repo "f.bin")) -eq $mainHash
  $pass = ($r.Exit -eq 0) -and $backToMainOk
  Rec $id "branch switch -f (dirty tree)" $pass "exit=$($r.Exit) roundtrip-hash-ok=$backToMainOk"
}

# ============================================================================
# CHK13/14 - stash push/apply round-trip, including under a phantom-index precondition
# Source: BUG-DES-3 (WIP lost when phantom-index is active after a merge --abort)
# ============================================================================
function Check-13-StashRoundtripPlain {
  $id = "CHK13-stash-roundtrip-plain"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c13-stash-plain" $Phase
  New-QaCommit $repo "f.bin" "base" 2 1300
  $headHash = Get-QaHash (Join-Path $repo "f.bin")
  New-QaBinaryFixture (Join-Path $repo "f.bin") 2 1301
  $wipHash = Get-QaHash (Join-Path $repo "f.bin")
  Invoke-MG $repo @("stash", "push", "-m", "wip") $Phase | Out-Null
  $revertedToHead = (Get-QaHashOrNull (Join-Path $repo "f.bin")) -eq $headHash
  Invoke-MG $repo @("stash", "pop") $Phase | Out-Null
  $restoredToWip = (Get-QaHashOrNull (Join-Path $repo "f.bin")) -eq $wipHash
  $pass = $revertedToHead -and $restoredToWip
  Rec $id "stash push; stash pop" $pass "reverted-to-head=$revertedToHead restored-to-wip=$restoredToWip"
}

function Check-14-StashRoundtripAfterPhantomIndex {
  $id = "CHK14-stash-roundtrip-after-phantom-index"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c14-stash-phantom" $Phase
  New-QaCommit $repo "seed.bin" "base" 1 1400
  Br $repo "a"; Sw $repo "a" | Out-Null
  New-QaCommit $repo "art.bin" "a edit" 2 1401
  Sw $repo "main" | Out-Null
  Br $repo "b"; Sw $repo "b" | Out-Null
  New-QaCommit $repo "art.bin" "b edit" 2 1402
  Invoke-MG $repo @("merge", "a") $Phase | Out-Null
  Invoke-MG $repo @("merge", "--abort", "a") $Phase | Out-Null
  Invoke-MG $repo @("reset", "--hard", "HEAD") $Phase | Out-Null   # -> phantom index state
  Add-Content (Join-Path $repo "art.bin") "WIP-EDIT-MARKER"
  $wipHash = Get-QaHash (Join-Path $repo "art.bin")
  Invoke-MG $repo @("stash", "push", "-m", "wip") $Phase | Out-Null
  Invoke-MG $repo @("stash", "apply") $Phase | Out-Null
  $pass = (Get-QaHashOrNull (Join-Path $repo "art.bin")) -eq $wipHash
  Rec $id "stash push+apply after phantom-index" $pass "wip-recovered=$pass"
}

# ============================================================================
# CHK15/16 - revert conflict handling
# Source: BUG-AUD-1 (conflicted revert exits 0), BUG-AUD-2 (revert --abort / reset --hard
# leaves phantom staged index)
# ============================================================================
function Check-15-RevertConflictNonzeroExit {
  $id = "CHK15-revert-conflict-nonzero-exit"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c15-revert-exit" $Phase
  New-QaCommit $repo "mix.bin" "v1" 1 1500
  New-QaCommit $repo "mix.bin" "v2" 1 1501
  $v2 = ((Invoke-MG $repo @("log", "--oneline", "-n", "1") $Phase).Out.Trim() -split " ")[0]
  New-QaCommit $repo "mix.bin" "v3" 1 1502
  $r = Invoke-MG $repo @("revert", $v2) $Phase
  $pass = $r.Exit -ne 0
  Rec $id "revert (conflicting)" $pass "exit=$($r.Exit)"
}

function Check-16-RevertConflictPhantomIndexClears {
  $id = "CHK16-revert-conflict-phantom-index-clears"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c16-revert-phantom" $Phase
  New-QaCommit $repo "mix.bin" "v1" 1 1600
  New-QaCommit $repo "mix.bin" "v2" 1 1601
  $v2 = ((Invoke-MG $repo @("log", "--oneline", "-n", "1") $Phase).Out.Trim() -split " ")[0]
  New-QaCommit $repo "mix.bin" "v3" 1 1602
  $head = ((Invoke-MG $repo @("log", "--oneline", "-n", "1") $Phase).Out.Trim() -split " ")[0]
  Invoke-MG $repo @("revert", $v2) $Phase | Out-Null
  Invoke-MG $repo @("revert", "--abort") $Phase | Out-Null
  Invoke-MG $repo @("reset", "--hard", $head) $Phase | Out-Null
  $statusOut = (Invoke-MG $repo @("status") $Phase).Out
  $pass = $statusOut -notmatch "(?i)new file"
  Rec $id "revert; revert --abort; reset --hard" $pass "phantom-staging-cleared=$pass"
}

# ============================================================================
# CHK17/18 - fsck must route through packs (not just loose objects)
# Source: BUG-CLI-A9, BUG-ML-6 ("Objects checked: 0" yet reports PERFECT after gc --repack;
# corruption in a pack goes undetected)
# ============================================================================
function Check-17-FsckCountsPackedObjects {
  $id = "CHK17-fsck-counts-packed-objects"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c17-fsck-pack-count" $Phase
  1..3 | ForEach-Object { New-QaCommit $repo "f$_.bin" "c$_" 1 (1700 + $_) }
  Invoke-MG $repo @("gc", "--repack", "-y") $Phase | Out-Null
  $out = (Invoke-MG $repo @("fsck") $Phase).Out
  $countOk = $false
  if ($out -match "Objects checked:\s*(\d+)") { $countOk = ([int]$Matches[1] -gt 0) }
  Rec $id "fsck (post gc --repack)" $countOk "objects-checked-gt-0=$countOk"
}

function Check-18-FsckDetectsPackCorruption {
  $id = "CHK18-fsck-detects-pack-corruption"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c18-fsck-pack-corrupt" $Phase
  1..3 | ForEach-Object { New-QaCommit $repo "f$_.bin" "c$_" 1 (1800 + $_) }
  Invoke-MG $repo @("gc", "--repack", "-y") $Phase | Out-Null
  $pack = Get-ChildItem (Join-Path $repo ".takewhale") -Recurse -File -Include "*.pack" -ErrorAction SilentlyContinue | Select-Object -First 1
  if (-not $pack) {
    Rec $id "fsck (corrupted pack)" "SKIP" "no .pack file produced by gc --repack"
    return
  }
  $bytes = [IO.File]::ReadAllBytes($pack.FullName)
  $mid = [int]($bytes.Length / 2)
  $bytes[$mid] = $bytes[$mid] -bxor 0xFF
  [IO.File]::WriteAllBytes($pack.FullName, $bytes)
  $out = (Invoke-MG $repo @("fsck") $Phase).Out
  $pass = $out -notmatch "(?i)PERFECT"
  Rec $id "fsck (corrupted pack)" $pass "corruption-detected=$pass pack=$($pack.Name)"
}

# ============================================================================
# CHK19 - bisect must iterate, not declare premature completion
# Source: BUG-ML-1 (bisect bad+good on first pair immediately claims "Bisect complete!"
# with untested commits in between)
# ============================================================================
function Check-19-BisectNoPrematureComplete {
  $id = "CHK19-bisect-no-premature-complete"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c19-bisect" $Phase
  1..6 | ForEach-Object { New-QaCommit $repo "f.bin" "c$_" 1 (1900 + $_) }
  $hashes = ((Invoke-MG $repo @("log") $Phase).Out -split "`n" | Select-String '^commit (\S+)') |
    ForEach-Object { $_.Matches[0].Groups[1].Value }
  $newest = $hashes[0]; $oldest = $hashes[-1]
  Invoke-MG $repo @("bisect", "start") $Phase | Out-Null
  Invoke-MG $repo @("bisect", "bad", $newest) $Phase | Out-Null
  $out = (Invoke-MG $repo @("bisect", "good", $oldest) $Phase).Out
  $pass = $out -notmatch "(?i)bisect complete"
  Invoke-MG $repo @("bisect", "reset") $Phase | Out-Null
  Rec $id "bisect start; bad; good (6 commits)" $pass "premature-complete=$(-not $pass)"
}

# ============================================================================
# CHK20 - push --repair heals a poisoned remote chunk
# Source: BUG-RM-3 (one bit-flipped remote object permanently poisons every clone; push
# --repair must strong-verify + force re-upload invalid remote objects)
# ============================================================================
function Check-20-PushRepairHealsPoisonedRemote {
  $id = "CHK20-push-repair-heals-poisoned-remote"
  if (-not (ShouldRun $id)) { return }
  $srv = $null
  try {
    $srv = Start-QaServer -Backend "local" -Phase $Phase
    $src = New-SandboxRepo "c20-src" $Phase
    New-QaCommit $src "plates\frame1.bin" "c1" 3 2001
    Invoke-MG $src @("remote", "add", "origin", $srv.Url) $Phase | Out-Null
    Invoke-MG $src @("push", "origin") $Phase | Out-Null
    $srcHash = Get-QaHash (Join-Path $src "plates\frame1.bin")

    # corrupt the largest object under the server's filesystem storage root
    $obj = Get-ChildItem (Join-Path $srv.DataDir "storage") -Recurse -File -ErrorAction SilentlyContinue |
      Sort-Object Length -Descending | Select-Object -First 1
    if (-not $obj) {
      Rec $id "push --repair" "SKIP" "no storage object found to corrupt under $($srv.DataDir)\storage"
      return
    }
    $bytes = [IO.File]::ReadAllBytes($obj.FullName)
    $mid = [int]($bytes.Length / 2)
    $bytes[$mid] = $bytes[$mid] -bxor 0xFF
    [IO.File]::WriteAllBytes($obj.FullName, $bytes)

    # Bounce the server process (same data dir, no re-init) so its in-memory
    # ODB cache (10MiB, odb/mod.rs) can't serve pre-corruption bytes - without
    # this the drill is invalid: clone1 gets cached-good data and
    # pre-repair-clone-detected-bad is always False.
    Stop-QaServer $srv
    $srvToml = Join-Path $srv.DataDir "server.toml"
    $rsOut = Join-Path $QA.Logs "server-local-$Phase-restart.out.log"
    $rsErr = Join-Path $QA.Logs "server-local-$Phase-restart.err.log"
    $proc2 = Start-Process -FilePath $QA.MGServer -ArgumentList @("--config", $srvToml) `
      -PassThru -NoNewWindow -RedirectStandardOutput $rsOut -RedirectStandardError $rsErr
    $srv.Proc = $proc2
    $baseUrl = ($srv.Url -replace '/[^/]+$', '')
    $ok = $false
    for ($i = 0; $i -lt 40; $i++) {
      try {
        if ((Invoke-WebRequest -Uri "$baseUrl/health" -UseBasicParsing -TimeoutSec 2 -ErrorAction Stop).StatusCode -eq 200) { $ok = $true; break }
      } catch {}
      Start-Sleep -Milliseconds 500
    }
    if (-not $ok) { Rec $id "push --repair" "SKIP" "server did not come back after corruption restart"; return }

    $clone1 = Join-Path $QA.Work "c20-clone1"
    if (Test-Path $clone1) { Remove-Item -Recurse -Force $clone1 }
    Invoke-MG $null @("clone", $srv.Url, $clone1) $Phase | Out-Null
    $cloneFailedOrBad = (-not (Test-Path (Join-Path $clone1 "plates\frame1.bin"))) -or
      ((Get-QaHashOrNull (Join-Path $clone1 "plates\frame1.bin")) -ne $srcHash)

    $rp = Invoke-MG $src @("push", "origin", "--repair") $Phase

    $clone2 = Join-Path $QA.Work "c20-clone2"
    if (Test-Path $clone2) { Remove-Item -Recurse -Force $clone2 }
    Invoke-MG $null @("clone", $srv.Url, $clone2) $Phase | Out-Null
    $healedOk = (Get-QaHashOrNull (Join-Path $clone2 "plates\frame1.bin")) -eq $srcHash

    $pass = $cloneFailedOrBad -and ($rp.Exit -eq 0) -and $healedOk
    Rec $id "push --repair" $pass "pre-repair-clone-detected-bad=$cloneFailedOrBad repair-exit=$($rp.Exit) post-repair-clone-hash-ok=$healedOk"
  } catch {
    if ("$_" -match "^SKIP:") { Rec $id "push --repair" "SKIP" "$_" } else { Rec $id "push --repair" $false "unexpected error: $_" }
  } finally { Stop-QaServer $srv }
}

# ============================================================================
# CHK21-26 - user-visible fixes on feat/release-v0.7.0-rc.1
# CHK21/22: cherry-pick / revert refuse an empty result (#97, 61fa6a2)
# CHK23/24: rebase drops a replayed commit that became empty; --keep-empty keeps it (#97)
# CHK25:    status after reset --soft lists only real changes (f7d960b)
# CHK26:    status stat cache still sees edits (#94, 7b57b8a)
# ============================================================================
function Get-QaHeadOid([string]$Repo) {
  return ((Invoke-MG $Repo @("log", "--oneline", "-n", "1") $Phase).Out.Trim() -split "\s+")[0]
}

function Get-QaCommitCount([string]$Repo) {
  $o = (Invoke-MG $Repo @("log", "--oneline") $Phase).Out
  return @($o -split "`n" | Where-Object { $_.Trim() }).Count
}

function Check-21-CherryPickEmptyRefused {
  $id = "CHK21-cherrypick-empty-refused"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c21-cp-empty" $Phase
  New-QaCommit $repo "base.bin" "base" 1 2101
  Br $repo "feature"; Sw $repo "feature" | Out-Null
  New-QaCommit $repo "f.bin" "feature adds f.bin" 1 2102
  $pick = Get-QaHeadOid $repo
  Sw $repo "main" | Out-Null
  $r1 = Invoke-MG $repo @("cherry-pick", $pick) $Phase
  $afterFirst = Get-QaHeadOid $repo
  $countFirst = Get-QaCommitCount $repo
  $r2 = Invoke-MG $repo @("cherry-pick", $pick) $Phase
  $headSame = (Get-QaHeadOid $repo) -eq $afterFirst
  $countSame = (Get-QaCommitCount $repo) -eq $countFirst
  $fsckOk = Test-QaFsckClean $repo
  $pass = ($r1.Exit -eq 0) -and ($r2.Exit -ne 0) -and $headSame -and $countSame -and $fsckOk
  Rec $id "cherry-pick same commit twice" $pass "first-exit=$($r1.Exit) second-exit=$($r2.Exit) (must be nonzero) head-unchanged=$headSame commits-unchanged=$countSame fsck=$fsckOk msg=$((($r2.Out -split "`n") | Select-Object -Last 1).Trim())"
}

function Check-22-RevertEmptyRefused {
  $id = "CHK22-revert-empty-refused"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c22-revert-empty" $Phase
  New-QaCommit $repo "a.bin" "first" 1 2201
  New-QaCommit $repo "b.bin" "add b" 1 2202
  $addB = Get-QaHeadOid $repo
  $r1 = Invoke-MG $repo @("revert", $addB) $Phase
  $afterFirst = Get-QaHeadOid $repo
  $countFirst = Get-QaCommitCount $repo
  $r2 = Invoke-MG $repo @("revert", $addB) $Phase
  $headSame = (Get-QaHeadOid $repo) -eq $afterFirst
  $countSame = (Get-QaCommitCount $repo) -eq $countFirst
  $fsckOk = Test-QaFsckClean $repo
  $pass = ($r1.Exit -eq 0) -and ($r2.Exit -ne 0) -and $headSame -and $countSame -and $fsckOk
  Rec $id "revert same commit twice" $pass "first-exit=$($r1.Exit) second-exit=$($r2.Exit) (must be nonzero) head-unchanged=$headSame commits-unchanged=$countSame fsck=$fsckOk msg=$((($r2.Out -split "`n") | Select-Object -Last 1).Trim())"
}

# feature adds same.bin; main adds the byte-identical same.bin; rebase feature onto main.
function New-QaRebaseEmptyRepo([string]$Name) {
  $repo = New-SandboxRepo $Name $Phase
  New-QaCommit $repo "base.bin" "base" 1 2301
  Br $repo "feature"; Sw $repo "feature" | Out-Null
  New-QaCommit $repo "same.bin" "feature adds same.bin" 1 2302
  Sw $repo "main" | Out-Null
  New-QaCommit $repo "same.bin" "main adds same.bin" 1 2302
  Sw $repo "feature" | Out-Null
  return $repo
}

function Check-23-RebaseDropsEmpty {
  $id = "CHK23-rebase-drops-empty"
  if (-not (ShouldRun $id)) { return }
  $repo = New-QaRebaseEmptyRepo "c23-rebase-empty"
  $mainOid = ((Invoke-MG $repo @("log", "--oneline", "-n", "1", "main") $Phase).Out.Trim() -split "\s+")[0]
  $sameHash = Get-QaHash (Join-Path $repo "same.bin")
  $r = Invoke-MG $repo @("rebase", "main") $Phase
  $head = Get-QaHeadOid $repo
  $dropped = ($head -eq $mainOid)
  $count = Get-QaCommitCount $repo
  $fileOk = (Get-QaHashOrNull (Join-Path $repo "same.bin")) -eq $sameHash
  $fsckOk = Test-QaFsckClean $repo
  $pass = ($r.Exit -eq 0) -and $dropped -and $fileOk -and $fsckOk
  Rec $id "rebase onto branch that already has the change" $pass "exit=$($r.Exit) head-equals-main=$dropped (feature=$head main=$mainOid) commits=$count file-ok=$fileOk fsck=$fsckOk"
}

function Check-24-RebaseKeepEmptyKept {
  $id = "CHK24-rebase-keep-empty-kept"
  if (-not (ShouldRun $id)) { return }
  $repo = New-QaRebaseEmptyRepo "c24-rebase-keep-empty"
  $mainOid = ((Invoke-MG $repo @("log", "--oneline", "-n", "1", "main") $Phase).Out.Trim() -split "\s+")[0]
  $sameHash = Get-QaHash (Join-Path $repo "same.bin")
  $r = Invoke-MG $repo @("rebase", "--keep-empty", "main") $Phase
  $head = Get-QaHeadOid $repo
  $kept = ($head -ne $mainOid)
  $count = Get-QaCommitCount $repo
  $fileOk = (Get-QaHashOrNull (Join-Path $repo "same.bin")) -eq $sameHash
  $fsckOk = Test-QaFsckClean $repo
  $pass = ($r.Exit -eq 0) -and $kept -and $fileOk -and $fsckOk
  Rec $id "rebase --keep-empty" $pass "exit=$($r.Exit) empty-commit-kept=$kept (feature=$head main=$mainOid) commits=$count file-ok=$fileOk fsck=$fsckOk"
}

function Check-25-StatusAfterSoftReset {
  $id = "CHK25-status-after-soft-reset"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c25-status-soft" $Phase
  New-QaCommit $repo "a.bin" "A" 1 2501
  New-QaCommit $repo "b.bin" "B" 1 2502
  $r = Invoke-MG $repo @("reset", "--soft", "HEAD~1") $Phase
  $s = Invoke-MG $repo @("status", "--porcelain") $Phase
  $lines = @($s.Out -split "`n" | ForEach-Object { $_.TrimEnd() } | Where-Object { $_ })
  $bStaged = @($lines | Where-Object { $_ -match '^A\s+b\.bin$' }).Count -eq 1
  $aListed = @($lines | Where-Object { $_ -match 'a\.bin' }).Count
  $pass = ($r.Exit -eq 0) -and ($s.Exit -eq 0) -and $bStaged -and ($aListed -eq 0) -and ($lines.Count -eq 1)
  Rec $id "reset --soft HEAD~1; status --porcelain" $pass "reset-exit=$($r.Exit) b-staged-as-A=$bStaged unchanged-a-listed=$aListed porcelain=[$($lines -join ' | ')]"
}

# Stat cache (#94): after the cache is warm, a same-size edit and a same-size replace-via-rename that
# restores the mtime must both still be reported. The cache keys on size+mtime+file id+change time
# (Windows: creation time), so the rename case changes the creation time and MUST re-hash.
# Honest scope: a binary WITHOUT the cache (pre-fix) hashes every file, so this passes there too; its
# value is regression protection for the cache. A cache keyed on size+mtime only would fail the rename case.
# Documented limit (NOT asserted): an in-place rewrite keeping size AND mtime hits the cache; that probe is
# reported in the detail only, as evidence the cache is consulted, and is compared with TAKEWHALE_STAT_CACHE=0.
function Check-26-StatusStatCacheSeesEdits {
  $id = "CHK26-status-statcache-sees-edits"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c26-statcache" $Phase
  foreach ($n in @("a", "b", "c")) { New-QaBinaryFixture (Join-Path $repo "$n.bin") 1 (2600 + [int][char]$n) }
  Invoke-MG $repo @("add", ".") $Phase | Out-Null
  Invoke-MG $repo @("commit", "-m", "abc") $Phase | Out-Null
  $old = (Get-Date).ToUniversalTime().AddHours(-1)
  foreach ($n in @("a", "b", "c")) { (Get-Item (Join-Path $repo "$n.bin")).LastWriteTimeUtc = $old }
  $st = { param($off)
    $saved = $env:TAKEWHALE_STAT_CACHE
    try { if ($off) { $env:TAKEWHALE_STAT_CACHE = "0" } else { Remove-Item Env:\TAKEWHALE_STAT_CACHE -EA SilentlyContinue }
      return (Invoke-MG $repo @("status", "--porcelain") $Phase).Out.Trim()
    } finally { if ($null -ne $saved) { $env:TAKEWHALE_STAT_CACHE = $saved } else { Remove-Item Env:\TAKEWHALE_STAT_CACHE -EA SilentlyContinue } }
  }
  $w1 = & $st $false; $w2 = & $st $false        # warm the cache, second run served from it
  $cacheFile = Test-Path (Join-Path $repo ".takewhale\stat-cache")
  $warmClean = ($w1 -eq "") -and ($w2 -eq "")
  # (1) same-size edit, new mtime
  New-QaBinaryFixture (Join-Path $repo "a.bin") 1 2691
  # (2) same-size replace via rename, mtime restored to the original
  $tmp = Join-Path $repo "b.tmp"
  New-QaBinaryFixture $tmp 1 2692
  (Get-Item $tmp).LastWriteTimeUtc = $old
  Move-Item -Force $tmp (Join-Path $repo "b.bin")
  $on = & $st $false
  $off = & $st $true
  $seesA = $on -match 'a\.bin'
  $seesB = $on -match 'b\.bin'
  $parity = ($on -eq $off)
  # informational probe: in-place rewrite, same size, same mtime (documented limit)
  New-QaBinaryFixture (Join-Path $repo "c.bin") 1 2693
  (Get-Item (Join-Path $repo "c.bin")).LastWriteTimeUtc = $old
  $probeOn = (& $st $false) -match 'c\.bin'; $probeOff = (& $st $true) -match 'c\.bin'
  $pass = $warmClean -and $seesA -and $seesB -and $parity -and $probeOff
  Rec $id "warm stat cache; same-size edit + rename-replace" $pass "warm-clean=$warmClean cache-file-present=$cacheFile sees-edit=$seesA sees-rename-replace=$seesB parity-with-cache-off=$parity | probe(in-place same size+mtime): cache-on-reports=$probeOn cache-off-reports=$probeOff (on=false,off=true means cache is live; both true is also fine)"
}

# ============================================================================
# CHK27-29 - QA-live regression gates (2026-11-23), local filesystem server.
# CHK27 BUG-032  push --force-with-lease must use the pusher's OWN last-seen tip
# CHK28 BUG-006  a fresh clone of a repo with two branches must pass fsck
# CHK29 BUG-033  pull that conflicts stops like merge (no "no tree result")
# ============================================================================
function New-QaSeededServerRepo([string]$Tag, $Srv, [string]$File = "base.bin", [int]$Seed = 2701) {
  $src = New-SandboxRepo "$Tag-src" $Phase
  New-QaCommit $src $File "v1" 1 $Seed
  Invoke-MG $src @("remote", "add", "origin", $Srv.Url) $Phase | Out-Null
  $p = Invoke-MG $src @("push", "origin") $Phase
  if ($p.Exit -ne 0) { throw "seed push failed: $($p.Out)" }
  return $src
}

function New-QaClone([string]$Name, $Srv) {
  $c = Join-Path $QA.Work $Name
  if (Test-Path $c) { Remove-Item -Recurse -Force $c }
  $r = Invoke-MG $null @("clone", $Srv.Url, $c) $Phase
  if ($r.Exit -ne 0) { throw "clone failed: $($r.Out)" }
  return $c
}

function Check-27-ForceWithLeaseRefusesStaleLease {
  $id = "CHK27-force-with-lease-refuses-stale"
  if (-not (ShouldRun $id)) { return }
  $srv = $null
  try {
    $srv = Start-QaServer -Backend "local" -Phase $Phase
    $seed = New-QaSeededServerRepo "c27" $srv
    $a = New-QaClone "c27-a" $srv
    $b = New-QaClone "c27-b" $srv
    # Ben pushes b1. Ana never fetches.
    New-QaCommit $b "ben.bin" "b1" 1 2702
    $bp = Invoke-MG $b @("push", "origin") $Phase
    New-QaCommit $a "ana.bin" "a1" 1 2703
    # Baseline: a plain push is refused, so the server really is ahead of Ana.
    $plain = Invoke-MG $a @("push", "origin") $Phase
    $lease = Invoke-MG $a @("push", "--force-with-lease", "origin", "main") $Phase
    $v = New-QaClone "c27-verify" $srv
    $benKept = Test-Path (Join-Path $v "ben.bin")
    $anaIn = Test-Path (Join-Path $v "ana.bin")
    # After Ana has seen Ben's tip the same command is allowed (the lease is valid).
    Invoke-MG $a @("fetch", "origin") $Phase | Out-Null
    $lease2 = Invoke-MG $a @("push", "--force-with-lease", "origin", "main") $Phase
    $pass = ($bp.Exit -eq 0) -and ($plain.Exit -ne 0) -and ($lease.Exit -ne 0) -and $benKept -and (-not $anaIn) -and ($lease2.Exit -eq 0)
    Rec $id "push --force-with-lease with a stale tracking ref" $pass "ben-push=$($bp.Exit) plain-push-exit=$($plain.Exit) stale-lease-exit=$($lease.Exit) server-kept-bens-work=$benKept anas-work-leaked=$anaIn lease-after-fetch-exit=$($lease2.Exit)"
  } catch {
    if ("$_" -match "^SKIP:") { Rec $id "force-with-lease" "SKIP" "$_" } else { Rec $id "force-with-lease" $false "unexpected error: $_" }
  } finally { Stop-QaServer $srv }
}

# CHK39 - push --all --force-with-lease is all-or-nothing (4f94e9c0, 3ee1da40): main is
# fresh, feat is stale (Ben advanced it). The push must fail naming feat AND leave main
# untouched on the server too - the old code wrote main first and then refused feat.
function Check-39-ForceWithLeaseAllOrNothing {
  $id = "CHK39-force-with-lease-all-or-nothing"
  if (-not (ShouldRun $id)) { return }
  $srv = $null
  try {
    $srv = Start-QaServer -Backend "local" -Phase $Phase
    $seed = New-QaSeededServerRepo "c39" $srv
    Br $seed "feat"
    $fp = Invoke-MG $seed @("push", "origin", "feat") $Phase
    $a = New-QaClone "c39-a" $srv
    $b = New-QaClone "c39-b" $srv
    # Ben advances feat on the server. Ana never fetches, so her feat lease is stale.
    Br $b "feat"; Sw $b "feat" | Out-Null
    New-QaCommit $b "ben-feat.bin" "b1" 1 3902
    $bp = Invoke-MG $b @("push", "origin", "feat") $Phase
    Br $a "feat"
    New-QaCommit $a "ana-main.bin" "a-main" 1 3903
    Sw $a "feat" | Out-Null
    New-QaCommit $a "ana-feat.bin" "a-feat" 1 3904
    $r = Invoke-MG $a @("push", "--all", "--force-with-lease", "origin") $Phase
    $names = @($r.Out -split "`r?`n" | Where-Object { $_ -match "feat" -and $_ -match "(?i)changed since last fetch" }).Count -gt 0
    $v = New-QaClone "c39-verify" $srv
    $mainClean = -not (Test-Path (Join-Path $v "ana-main.bin"))
    Sw $v "feat" | Out-Null
    $benKept = Test-Path (Join-Path $v "ben-feat.bin")
    $anaFeatIn = Test-Path (Join-Path $v "ana-feat.bin")
    $pass = ($fp.Exit -eq 0) -and ($bp.Exit -eq 0) -and ($r.Exit -ne 0) -and $names -and $mainClean -and $benKept -and (-not $anaFeatIn)
    Rec $id "push --all --force-with-lease with one stale branch" $pass "seed-feat-push=$($fp.Exit) ben-push=$($bp.Exit) lease-push-exit=$($r.Exit) (must be nonzero) names-feat-and-reason=$names server-main-untouched=$mainClean server-feat-kept-bens-work=$benKept anas-feat-leaked=$anaFeatIn"
  } catch {
    if ("$_" -match "^SKIP:") { Rec $id "force-with-lease all-or-nothing" "SKIP" "$_" } else { Rec $id "force-with-lease all-or-nothing" $false "unexpected error: $_" }
  } finally { Stop-QaServer $srv }
}

function Check-28-CloneOfTwoBranchesPassesFsck {
  $id = "CHK28-clone-two-branches-fsck"
  if (-not (ShouldRun $id)) { return }
  $srv = $null
  try {
    $srv = Start-QaServer -Backend "local" -Phase $Phase
    $src = New-SandboxRepo "c28-src" $Phase
    New-QaCommit $src "m.bin" "main file" 1 2801
    Br $src "feat"; Sw $src "feat" | Out-Null
    New-QaCommit $src "f.bin" "feat file" 1 2802
    $featHash = Get-QaHash (Join-Path $src "f.bin")
    Sw $src "main" | Out-Null
    Invoke-MG $src @("remote", "add", "origin", $srv.Url) $Phase | Out-Null
    $p = Invoke-MG $src @("push", "--all", "origin") $Phase
    $c = New-QaClone "c28-clone" $srv
    $fs = Invoke-MG $c @("fsck", "--full") $Phase
    $clean = ($fs.Exit -eq 0) -and ($fs.Out -notmatch "(?i)missing commit")
    $ve = Invoke-MG $c @("verify") $Phase
    $sw = Sw $c "feat"
    $got = if (Test-Path (Join-Path $c "f.bin")) { Get-QaHash (Join-Path $c "f.bin") } else { "" }
    $fs2 = Invoke-MG $c @("fsck", "--full") $Phase
    $pass = ($p.Exit -eq 0) -and $clean -and ($ve.Exit -eq 0) -and ($sw.Exit -eq 0) -and ($got -eq $featHash) -and ($fs2.Exit -eq 0)
    Rec $id "clone with 2 branches: fsck clean, branch switch downloads the other" $pass "push-all=$($p.Exit) fsck-after-clone=$($fs.Exit) verify=$($ve.Exit) switch-exit=$($sw.Exit) feat-bytes-ok=$($got -eq $featHash) fsck-after-switch=$($fs2.Exit)"
  } catch {
    if ("$_" -match "^SKIP:") { Rec $id "clone fsck" "SKIP" "$_" } else { Rec $id "clone fsck" $false "unexpected error: $_" }
  } finally { Stop-QaServer $srv }
}

function Check-29-PullConflictStopsLikeMerge {
  $id = "CHK29-pull-conflict-stops-like-merge"
  if (-not (ShouldRun $id)) { return }
  $srv = $null
  try {
    $srv = Start-QaServer -Backend "local" -Phase $Phase
    $src = New-SandboxRepo "c29-src" $Phase
    [IO.File]::WriteAllText((Join-Path $src "notes.txt"), "line1`nline2`nline3`n")
    Invoke-MG $src @("add", "notes.txt") $Phase | Out-Null
    Invoke-MG $src @("commit", "-m", "base") $Phase | Out-Null
    Invoke-MG $src @("remote", "add", "origin", $srv.Url) $Phase | Out-Null
    Invoke-MG $src @("push", "origin") $Phase | Out-Null
    $a = New-QaClone "c29-a" $srv
    $b = New-QaClone "c29-b" $srv
    [IO.File]::WriteAllText((Join-Path $b "notes.txt"), "line1`nBEN`nline3`n")
    Invoke-MG $b @("add", "notes.txt") $Phase | Out-Null
    Invoke-MG $b @("commit", "-m", "ben") $Phase | Out-Null
    Invoke-MG $b @("push", "origin") $Phase | Out-Null
    [IO.File]::WriteAllText((Join-Path $a "notes.txt"), "line1`nANA`nline3`n")
    Invoke-MG $a @("add", "notes.txt") $Phase | Out-Null
    Invoke-MG $a @("commit", "-m", "ana") $Phase | Out-Null
    $pl = Invoke-MG $a @("pull", "origin", "main") $Phase
    $stopped = Test-Path (Join-Path $a ".takewhale\MERGE_HEAD")
    $notes = if (Test-Path (Join-Path $a "notes.txt")) { [IO.File]::ReadAllText((Join-Path $a "notes.txt")) } else { "" }
    $markers = ($notes -match "<<<<<<<") -and ($notes -match "ANA") -and ($notes -match "BEN")
    $ab = Invoke-MG $a @("merge", "--abort") $Phase
    $restored = ([IO.File]::ReadAllText((Join-Path $a "notes.txt")) -eq "line1`nANA`nline3`n")
    $pass = ($pl.Exit -ne 0) -and ($pl.Out -notmatch "no tree result") -and $stopped -and $markers -and ($ab.Exit -eq 0) -and $restored
    Rec $id "pull with a conflict writes merge state and markers" $pass "pull-exit=$($pl.Exit) no-'no tree result'=$($pl.Out -notmatch 'no tree result') merge-state=$stopped both-sides-in-markers=$markers abort-exit=$($ab.Exit) own-edit-restored=$restored"
  } catch {
    if ("$_" -match "^SKIP:") { Rec $id "pull conflict" "SKIP" "$_" } else { Rec $id "pull conflict" $false "unexpected error: $_" }
  } finally { Stop-QaServer $srv }
}

# ============================================================================
# Generic op matrix: {reset --soft/--mixed/--hard+reflog, revert, stash, switch(dirty),
# merge --no-ff, cherry-pick, rebase} against a fresh 2-branch binary-file repo each time.
# ============================================================================
function New-QaMatrixRepo([string]$Name) {
  $repo = New-SandboxRepo $Name $Phase
  New-QaCommit $repo "base.bin" "base" 2 9001
  Br $repo "topic"; Sw $repo "topic" | Out-Null
  New-QaCommit $repo "topic.bin" "topic adds topic.bin" 2 9002
  Sw $repo "main" | Out-Null
  New-QaCommit $repo "mainfile.bin" "main adds mainfile.bin" 2 9003
  return $repo
}

function Matrix-ResetSoftMixedHard {
  foreach ($mode in @("soft", "mixed", "hard")) {
    $id = "MATRIX-reset-$mode"
    if (-not (ShouldRun $id)) { continue }
    $repo = New-SandboxRepo "mx-reset-$mode" $Phase
    New-QaCommit $repo "base.bin" "base" 2 9101
    New-QaCommit $repo "extra.bin" "extra" 2 9102
    $extraHash = Get-QaHash (Join-Path $repo "extra.bin")
    $preOid = ((Invoke-MG $repo @("log", "--oneline", "-n", "1") $Phase).Out.Trim() -split "\s+")[0]
    $args = @("reset")
    if ($mode -ne "mixed") { $args += "--$mode" }
    $args += "HEAD~1"
    $r = Invoke-MG $repo $args $Phase
    if ($mode -eq "hard") {
      $gone = -not (Test-Path (Join-Path $repo "extra.bin"))
      # reflog-based recovery: the pre-reset commit must still be listed in reflog and recoverable
      $reflogOut = (Invoke-MG $repo @("reflog") $Phase).Out
      $inReflog = $reflogOut -match [regex]::Escape($preOid.Substring(0, [Math]::Min(7, $preOid.Length)))
      Invoke-MG $repo @("reset", "--hard", $preOid) $Phase | Out-Null
      $recovered = (Get-QaHashOrNull (Join-Path $repo "extra.bin")) -eq $extraHash
      $pass = ($r.Exit -eq 0) -and $gone -and $inReflog -and $recovered
      Rec $id "reset --hard HEAD~1 + reflog recovery" $pass "exit=$($r.Exit) worktree-cleared=$gone pre-reset-oid-in-reflog=$inReflog reflog-recovery-ok=$recovered"
    } else {
      $kept = (Get-QaHashOrNull (Join-Path $repo "extra.bin")) -eq $extraHash
      $pass = ($r.Exit -eq 0) -and $kept
      Rec $id "reset --$mode HEAD~1" $pass "exit=$($r.Exit) worktree-file-kept=$kept"
    }
  }
}

function Matrix-Revert {
  $id = "MATRIX-revert"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "mx-revert" $Phase
  New-QaCommit $repo "f.bin" "v1" 2 9201
  $v1Hash = Get-QaHash (Join-Path $repo "f.bin")
  New-QaCommit $repo "f.bin" "v2" 2 9202
  $r = Invoke-MG $repo @("revert", "HEAD") $Phase
  $reverted = (Get-QaHashOrNull (Join-Path $repo "f.bin")) -eq $v1Hash
  $fsckOk = Test-QaFsckClean $repo
  $pass = ($r.Exit -eq 0) -and $reverted -and $fsckOk
  Rec $id "revert HEAD (clean, no conflict)" $pass "exit=$($r.Exit) reverted-to-v1=$reverted fsck=$fsckOk"
}

function Matrix-Stash {
  $id = "MATRIX-stash"
  if (-not (ShouldRun $id)) { return }
  $repo = New-QaMatrixRepo "mx-stash"
  $headHash = Get-QaHash (Join-Path $repo "mainfile.bin")
  New-QaBinaryFixture (Join-Path $repo "mainfile.bin") 2 9301
  $wipHash = Get-QaHash (Join-Path $repo "mainfile.bin")
  Invoke-MG $repo @("stash", "push", "-m", "mx") $Phase | Out-Null
  $poppedFromHead = (Get-QaHashOrNull (Join-Path $repo "mainfile.bin")) -eq $headHash
  Invoke-MG $repo @("stash", "pop") $Phase | Out-Null
  $restored = (Get-QaHashOrNull (Join-Path $repo "mainfile.bin")) -eq $wipHash
  $pass = $poppedFromHead -and $restored
  Rec $id "stash push; stash pop" $pass "clean-after-push=$poppedFromHead wip-restored=$restored"
}

function Matrix-SwitchDirty {
  $id = "MATRIX-switch-dirty"
  if (-not (ShouldRun $id)) { return }
  $repo = New-QaMatrixRepo "mx-switch-dirty"
  $dirty = New-Object byte[] (256KB)
  (New-Object System.Random(9401)).NextBytes($dirty)
  [IO.File]::WriteAllBytes((Join-Path $repo "topic.bin"), $dirty)
  $dirtyHash = (Get-FileHash -Algorithm SHA256 -InputStream ([IO.MemoryStream]::new($dirty))).Hash
  $r = Invoke-MG $repo @("branch", "switch", "topic") $Phase
  $preserved = (Get-QaHashOrNull (Join-Path $repo "topic.bin")) -eq $dirtyHash
  $pass = $preserved -or ($r.Exit -ne 0)
  Rec $id "branch switch (dirty tree, no -f)" $pass "exit=$($r.Exit) dirty-work-preserved=$preserved"
}

function Matrix-MergeNoFF {
  $id = "MATRIX-merge-noff"
  if (-not (ShouldRun $id)) { return }
  $repo = New-QaMatrixRepo "mx-merge-noff"
  $mainHash = Get-QaHash (Join-Path $repo "mainfile.bin")
  Sw $repo "topic" | Out-Null
  $topicHash = Get-QaHash (Join-Path $repo "topic.bin")
  Sw $repo "main" | Out-Null
  $r = Invoke-MG $repo @("merge", "--no-ff", "topic") $Phase
  $ok = ((Get-QaHashOrNull (Join-Path $repo "mainfile.bin")) -eq $mainHash) -and
        ((Get-QaHashOrNull (Join-Path $repo "topic.bin")) -eq $topicHash)
  $fsckOk = Test-QaFsckClean $repo
  $pass = ($r.Exit -eq 0) -and $ok -and $fsckOk
  Rec $id "merge --no-ff topic" $pass "exit=$($r.Exit) hashes-ok=$ok fsck=$fsckOk"
}

function Matrix-CherryPick {
  $id = "MATRIX-cherrypick"
  if (-not (ShouldRun $id)) { return }
  $repo = New-QaMatrixRepo "mx-cherrypick"
  $mainHash = Get-QaHash (Join-Path $repo "mainfile.bin")
  Sw $repo "topic" | Out-Null
  $topicHash = Get-QaHash (Join-Path $repo "topic.bin")
  $cp = ((Invoke-MG $repo @("log", "--oneline", "-n", "1") $Phase).Out.Trim() -split " ")[0]
  Sw $repo "main" | Out-Null
  $r = Invoke-MG $repo @("cherry-pick", $cp) $Phase
  $ok = ((Get-QaHashOrNull (Join-Path $repo "mainfile.bin")) -eq $mainHash) -and
        ((Get-QaHashOrNull (Join-Path $repo "topic.bin")) -eq $topicHash)
  $fsckOk = Test-QaFsckClean $repo
  $pass = ($r.Exit -eq 0) -and $ok -and $fsckOk
  Rec $id "cherry-pick topic's commit onto main" $pass "exit=$($r.Exit) hashes-ok=$ok fsck=$fsckOk"
}

function Matrix-Rebase {
  $id = "MATRIX-rebase"
  if (-not (ShouldRun $id)) { return }
  $repo = New-QaMatrixRepo "mx-rebase"
  $mainHash = Get-QaHash (Join-Path $repo "mainfile.bin")
  Sw $repo "topic" | Out-Null
  $topicHash = Get-QaHash (Join-Path $repo "topic.bin")
  $r = Invoke-MG $repo @("rebase", "main") $Phase
  $ok = ((Get-QaHashOrNull (Join-Path $repo "mainfile.bin")) -eq $mainHash) -and
        ((Get-QaHashOrNull (Join-Path $repo "topic.bin")) -eq $topicHash)
  $fsckOk = Test-QaFsckClean $repo
  $pass = ($r.Exit -eq 0) -and $ok -and $fsckOk
  Rec $id "rebase topic onto main" $pass "exit=$($r.Exit) hashes-ok=$ok fsck=$fsckOk"
}

# ============================================================================
# CHK30-36 - History-shaping CLI features: cherry-pick --onto, rebase UPSTREAM BRANCH,
# log A..B / A...B, diff -p. These checks use TEXT fixtures (line hunks need text).
# ============================================================================
function New-QaTextCommit([string]$Repo, [string]$RelPath, [string]$Text, [string]$Msg) {
  [IO.File]::WriteAllText((Join-Path $Repo $RelPath), $Text)
  Invoke-MG $Repo @("add", $RelPath) $Phase | Out-Null
  Invoke-MG $Repo @("commit", "-m", $Msg) $Phase | Out-Null
}

function Get-QaTip([string]$Repo, [string]$Branch) {
  $r = Invoke-MG $Repo @("log", "--oneline", "-n", "1", $Branch) $Phase
  # unique sentinel per failed read, so two failed reads never compare equal
  if ($r.Exit -ne 0) { return "ERR-$([guid]::NewGuid())" }
  return ($r.Out.Trim() -split "\s+")[0]
}

function Get-QaCurrentBranch([string]$Repo) {
  $l = (Invoke-MG $Repo @("branch", "list") $Phase).Out -split "`n" | Where-Object { $_ -match '^\s*\*' } | Select-Object -First 1
  return ("$l" -replace '^\s*\*\s*', '').Trim()
}

function Get-QaRangeCount([string]$Repo, [string]$Range) {
  $r = Invoke-MG $Repo @("log", "--oneline", $Range) $Phase
  if ($r.Exit -ne 0) { return -1 }
  # count only oneline commit rows; "No commits to show" and error text are not commits
  return @($r.Out -split "`n" | Where-Object { $_ -match '^[0-9a-f]{7} ' }).Count
}

function Check-30-CherryPickOntoCopiesWithoutSwitch {
  $id = "CHK30-cherrypick-onto-copies-without-switch"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c30-cp-onto" $Phase
  New-QaTextCommit $repo "t.txt" "a`nb`n" "base"
  Br $repo "feature"; Br $repo "topic"
  Sw $repo "feature" | Out-Null
  New-QaTextCommit $repo "f.txt" "from feature`n" "feature adds f.txt"
  $pick = Get-QaTip $repo "feature"
  Sw $repo "main" | Out-Null
  $mainTip = Get-QaTip $repo "main"
  $topicBefore = Get-QaTip $repo "topic"
  $tHash = Get-QaHash (Join-Path $repo "t.txt")
  $r = Invoke-MG $repo @("cherry-pick", "--onto", "topic", "-x", $pick) $Phase
  $topicAfter = Get-QaTip $repo "topic"
  $moved = $topicAfter -ne $topicBefore
  $topicHas = (Get-QaRangeCount $repo "main..topic") -eq 1
  $mainSame = (Get-QaTip $repo "main") -eq $mainTip
  $stayed = (Get-QaCurrentBranch $repo) -eq "main"
  $wtSame = (-not (Test-Path (Join-Path $repo "f.txt"))) -and ((Get-QaHash (Join-Path $repo "t.txt")) -eq $tHash)
  $fsckOk = Test-QaFsckClean $repo
  # a COPY, not a fast-forward: topic's tip is a new commit, carries f.txt's content, and -x left its trailer
  $isCopy = $topicAfter -ne $pick
  $content = (Invoke-MG $repo @("diff", "main", "topic", "-p") $Phase).Out -match '(?m)^\+from feature\s*$'
  $trailer = (Invoke-MG $repo @("show", "topic") $Phase).Out -match 'cherry picked from commit'
  $pass = ($r.Exit -eq 0) -and $moved -and $topicHas -and $mainSame -and $stayed -and $wtSame -and $fsckOk -and $isCopy -and $content -and $trailer
  Rec $id "cherry-pick --onto topic -x <commit> from main" $pass "exit=$($r.Exit) topic-moved=$moved topic-one-ahead=$topicHas main-tip-same=$mainSame head-still-main=$stayed worktree-same=$wtSame fsck=$fsckOk new-commit-not-ff=$isCopy content-on-topic=$content x-trailer=$trailer"
}

function Check-31-CherryPickOntoRefusals {
  $id = "CHK31-cherrypick-onto-refuses-conflict-and-alias"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c31-cp-onto-refuse" $Phase
  New-QaTextCommit $repo "t.txt" "base`n" "base"
  Br $repo "feature"; Br $repo "topic"
  Sw $repo "topic" | Out-Null
  New-QaTextCommit $repo "t.txt" "topic edit`n" "topic edits t"
  Sw $repo "feature" | Out-Null
  New-QaTextCommit $repo "t.txt" "feature edit`n" "feature edits t"
  $pick = Get-QaTip $repo "feature"
  Sw $repo "main" | Out-Null
  $topicBefore = Get-QaTip $repo "topic"
  $mainTip = Get-QaTip $repo "main"
  $tHash = Get-QaHash (Join-Path $repo "t.txt")
  $r = Invoke-MG $repo @("cherry-pick", "--onto", "topic", $pick) $Phase
  $topicSame = (Get-QaTip $repo "topic") -eq $topicBefore
  $mainSame = (Get-QaTip $repo "main") -eq $mainTip
  $stayed = (Get-QaCurrentBranch $repo) -eq "main"
  $wtSame = (Get-QaHash (Join-Path $repo "t.txt")) -eq $tHash
  # another spelling of an existing branch name must be refused, not silently create/alias
  $ra = Invoke-MG $repo @("cherry-pick", "--onto", "MAIN", $pick) $Phase
  $mainSame2 = (Get-QaTip $repo "main") -eq $mainTip
  $why1 = $r.Out -match 'conflicts in'
  $why2 = $ra.Out -match 'case-sensitive'
  $fsckOk = Test-QaFsckClean $repo
  $pass = $why1 -and $why2 -and ($r.Exit -ne 0) -and $topicSame -and $mainSame -and $stayed -and $wtSame -and ($ra.Exit -ne 0) -and $mainSame2 -and $fsckOk
  Rec $id "cherry-pick --onto with a conflicting commit, and --onto MAIN" $pass "conflict-exit=$($r.Exit) (must be nonzero) topic-tip-same=$topicSame main-tip-same=$mainSame head-still-main=$stayed worktree-same=$wtSame alias-exit=$($ra.Exit) (must be nonzero) main-tip-same-after-alias=$mainSame2 reason-conflicts-in=$why1 reason-case-sensitive=$why2 fsck=$fsckOk"
}

function Check-32-RebaseUpstreamBranch {
  $id = "CHK32-rebase-upstream-branch-switches-and-rebases"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c32-rebase-ub" $Phase
  New-QaTextCommit $repo "t.txt" "base`n" "base"
  Br $repo "feature"; Sw $repo "feature" | Out-Null
  New-QaTextCommit $repo "f1.txt" "f1`n" "feature one"
  New-QaTextCommit $repo "f2.txt" "f2`n" "feature two"
  Sw $repo "main" | Out-Null
  New-QaTextCommit $repo "m1.txt" "m1`n" "main one"
  $r = Invoke-MG $repo @("rebase", "main", "feature") $Phase
  $onFeature = (Get-QaCurrentBranch $repo) -eq "feature"
  $ahead = (Get-QaRangeCount $repo "main..feature") -eq 2
  $behind = (Get-QaRangeCount $repo "main...feature") -eq 2   # main contained: symmetric diff is just feature's 2
  $files = (Test-Path (Join-Path $repo "m1.txt")) -and (Test-Path (Join-Path $repo "f1.txt")) -and (Test-Path (Join-Path $repo "f2.txt"))
  $fsckOk = Test-QaFsckClean $repo
  $pass = ($r.Exit -eq 0) -and $onFeature -and $ahead -and $behind -and $files -and $fsckOk
  Rec $id "rebase main feature (run from main)" $pass "exit=$($r.Exit) head-on-feature=$onFeature feature-2-ahead-of-main=$ahead main-fully-contained=$behind all-files-present=$files fsck=$fsckOk"
}

function Check-33-RebaseRefusesBeforeSwitch {
  $id = "CHK33-rebase-refusal-leaves-head-on-original-branch"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c33-rebase-refuse" $Phase
  New-QaTextCommit $repo "t.txt" "base`n" "base"
  Br $repo "feature"; Sw $repo "feature" | Out-Null
  New-QaTextCommit $repo "f1.txt" "f1`n" "feature one"
  Sw $repo "main" | Out-Null
  $featTip = Get-QaTip $repo "feature"
  $r = Invoke-MG $repo @("rebase", "no-such-upstream", "feature") $Phase
  $stayed = (Get-QaCurrentBranch $repo) -eq "main"
  $featSame = (Get-QaTip $repo "feature") -eq $featTip
  $r2 = Invoke-MG $repo @("rebase", "main", "no-such-branch") $Phase
  $stayed2 = (Get-QaCurrentBranch $repo) -eq "main"
  # pre-flight only: from a third branch, an untracked file that main tracks (and feature does not)
  Br $repo "third"
  New-QaTextCommit $repo "u.txt" "tracked on main`n" "main adds u.txt"
  Sw $repo "third" | Out-Null
  $uPath = Join-Path $repo "u.txt"
  [IO.File]::WriteAllText($uPath, "local untracked`n")
  $uHash = Get-QaHash $uPath
  $r3 = Invoke-MG $repo @("rebase", "main", "feature") $Phase
  $stayed3 = (Get-QaCurrentBranch $repo) -eq "third"
  $uSame = (Get-QaHashOrNull $uPath) -eq $uHash
  $featSame3 = (Get-QaTip $repo "feature") -eq $featTip
  $fsckOk = Test-QaFsckClean $repo
  $pass = ($r.Exit -ne 0) -and $stayed -and $featSame -and ($r2.Exit -ne 0) -and $stayed2 -and $fsckOk -and ($r3.Exit -ne 0) -and $stayed3 -and $uSame -and $featSame3
  Rec $id "rebase with a bad upstream, then a missing branch" $pass "bad-upstream-exit=$($r.Exit) (must be nonzero) head-still-main=$stayed feature-tip-same=$featSame missing-branch-exit=$($r2.Exit) (must be nonzero) head-still-main2=$stayed2 untracked-clash-exit=$($r3.Exit) (must be nonzero) head-still-third=$stayed3 untracked-file-same=$uSame feature-tip-same2=$featSame3 fsck=$fsckOk"
}

function Check-34-LogRanges {
  $id = "CHK34-log-two-and-three-dot-ranges"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c34-log-ranges" $Phase
  New-QaTextCommit $repo "t.txt" "base`n" "base"
  Br $repo "feature"
  New-QaTextCommit $repo "m1.txt" "m1`n" "main one"
  New-QaTextCommit $repo "m2.txt" "m2`n" "main two"
  Sw $repo "feature" | Out-Null
  New-QaTextCommit $repo "f1.txt" "f1`n" "feature one"
  New-QaTextCommit $repo "f2.txt" "f2`n" "feature two"
  New-QaTextCommit $repo "f3.txt" "f3`n" "feature three"
  $two = Get-QaRangeCount $repo "main..feature"
  $three = Get-QaRangeCount $repo "main...feature"
  $pass = ($two -eq 3) -and ($three -eq 5)
  Rec $id "log main..feature / main...feature" $pass "two-dot=$two (want 3) three-dot=$three (want 5)"
}

function Check-35-DiffPatchTextHunks {
  $id = "CHK35-diff-patch-text-hunks"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c35-diff-patch-text" $Phase
  New-QaTextCommit $repo "t.txt" "alpha`nbeta`ngamma`n" "base"
  [IO.File]::WriteAllText((Join-Path $repo "t.txt"), "alpha`nBETA-NEW`ngamma`n")
  $r = Invoke-MG $repo @("diff", "-p") $Phase
  $hunk = $r.Out -match '(?m)^@@ '
  $minus = $r.Out -match '(?m)^-beta\s*$'
  $plus = $r.Out -match '(?m)^\+BETA-NEW\s*$'
  $m = Invoke-MG $repo @("diff", "--patch", "--machine") $Phase
  $machine = ($m.Out -match '"hunks"') -and ($m.Out -match 'BETA-NEW')
  $pass = ($r.Exit -eq 0) -and $hunk -and $minus -and $plus -and $machine
  Rec $id "diff -p on a modified text file" $pass "exit=$($r.Exit) @@-header=$hunk -old-line=$minus +new-line=$plus machine-hunks=$machine"
}

function Check-36-DiffPatchBinaryNoHunks {
  $id = "CHK36-diff-patch-binary-no-hunks"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c36-diff-patch-bin" $Phase
  New-QaCommit $repo "b.bin" "base binary" 1 3601
  New-QaBinaryFixture (Join-Path $repo "b.bin") 1 3602
  $r = Invoke-MG $repo @("diff", "-p") $Phase
  $noHunk = $r.Out -notmatch '(?m)^@@ '
  $says = $r.Out -match '(?i)binary file|too large'
  $pass = ($r.Exit -eq 0) -and $noHunk -and $says
  Rec $id "diff -p on a modified binary file" $pass "exit=$($r.Exit) no-@@=$noHunk says-binary=$says"
}

# CHK37 - restore discards chosen files only, and only after a yes (f136a9e6, 69972ddc).
function Check-37-RestorePerFileDiscard {
  $id = "CHK37-restore-per-file-discard"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c37-restore" $Phase
  New-QaTextCommit $repo "a.txt" "a saved`n" "a"
  New-QaTextCommit $repo "b.txt" "b saved`n" "b"
  $aP = Join-Path $repo "a.txt"; $bP = Join-Path $repo "b.txt"; $nP = Join-Path $repo "n.txt"
  [IO.File]::WriteAllText($aP, "a EDITED`n"); [IO.File]::WriteAllText($bP, "b EDITED`n")
  # No --yes and stdin is not a terminal (piped empty stdin, never the launcher console): refused before any file is touched.
  $ask = Invoke-MG $repo @("restore", "--", "a.txt") $Phase 120 @("")
  $refused = ($ask.Exit -ne 0) -and ($ask.Out -match "--yes") -and ([IO.File]::ReadAllText($aP) -eq "a EDITED`n")
  $yes = Invoke-MG $repo @("restore", "--yes", "--", "a.txt") $Phase
  $aBack = [IO.File]::ReadAllText($aP) -eq "a saved`n"
  $bKept = [IO.File]::ReadAllText($bP) -eq "b EDITED`n"
  $said = $yes.Out -match "Restored a\.txt"
  # A file that was never saved is not deleted unless --delete-new is also given.
  [IO.File]::WriteAllText($nP, "never saved`n")
  $nd = Invoke-MG $repo @("restore", "--yes", "--", "n.txt") $Phase
  $nKept = (Test-Path $nP) -and ($nd.Out -match "--delete-new")
  $pass = $refused -and ($yes.Exit -eq 0) -and $aBack -and $bKept -and $said -and ($nd.Exit -ne 0) -and $nKept
  Rec $id "restore one file: confirm needed, --yes restores only that file" $pass "no-yes-refused-and-untouched=$refused (exit=$($ask.Exit)) yes-exit=$($yes.Exit) a-restored=$aBack b-still-edited=$bKept said-Restored=$said new-file-exit=$($nd.Exit) (must be nonzero) new-file-kept-and-names-flag=$nKept"
}

# CHK38 - show --output creates missing folders and never half-writes (3f49ba30).
function Check-38-ShowOutputAtomicCreatesFolders {
  $id = "CHK38-show-output-atomic-creates-folders"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c38-show-output" $Phase
  $objs = Join-Path $repo ".takewhale\objects"
  [IO.File]::WriteAllText((Join-Path $repo "a.txt"), "saved version`n")
  $before = @(Get-ChildItem -Path $objs -Recurse -File -Force -EA SilentlyContinue | ForEach-Object { $_.FullName })
  Invoke-MG $repo @("add", "a.txt") $Phase | Out-Null
  $added = @(Get-ChildItem -Path $objs -Recurse -File -Force -EA SilentlyContinue | ForEach-Object { $_.FullName } | Where-Object { $before -notcontains $_ })
  Invoke-MG $repo @("commit", "-m", "c") $Phase | Out-Null
  $deep = Join-Path $repo "gone\deeper\a.txt"
  $ok = Invoke-MG $repo @("show", "HEAD:a.txt", "--output", $deep) $Phase
  $made = (Test-Path $deep) -and ([IO.File]::ReadAllText($deep) -eq "saved version`n")
  # Lose the blob: the read fails, and the existing target must keep its bytes.
  foreach ($f in $added) { Remove-Item -LiteralPath $f -Force }
  $target = Join-Path $repo "out.txt"
  [IO.File]::WriteAllText($target, "my unsaved work")
  $bad = Invoke-MG $repo @("show", "HEAD:a.txt", "--output", $target) $Phase
  $kept = [IO.File]::ReadAllText($target) -eq "my unsaved work"
  $pass = ($added.Count -gt 0) -and ($ok.Exit -eq 0) -and $made -and ($bad.Exit -ne 0) -and $kept
  Rec $id "show --output into a missing folder; failed read leaves target alone" $pass "blob-files-removed=$($added.Count) deep-exit=$($ok.Exit) folders-created-and-bytes-ok=$made failed-read-exit=$($bad.Exit) (must be nonzero) target-untouched=$kept"
}

# CHK40 - tag rm / tag ls are the verbs, not tag names (f796ed93). The lock ls half needs a
# server and lives in 06_remote (lockshort-ls).
function Check-40-ShorthandVerbsTag {
  $id = "CHK40-shorthand-verbs-tag-rm-ls"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c40-tag-verbs" $Phase
  New-QaTextCommit $repo "t.txt" "base`n" "base"
  $c1 = Invoke-MG $repo @("tag", "create", "v1") $Phase
  $c2 = Invoke-MG $repo @("tag", "v2") $Phase   # bare name is still the create shorthand
  $ls = Invoke-MG $repo @("tag", "ls") $Phase
  $lsBoth = ($ls.Exit -eq 0) -and ($ls.Out -match "v1") -and ($ls.Out -match "v2")
  $rm = Invoke-MG $repo @("tag", "rm", "-f", "v1") $Phase
  $list = Invoke-MG $repo @("tag", "list") $Phase
  $gone = ($list.Out -notmatch "v1") -and ($list.Out -match "v2")
  # The old bug turned `tag rm v1` into `tag create rm v1`: no tag may be named rm/ls.
  $noJunk = $list.Out -notmatch '(?m)^\W*(rm|ls)\b'
  $pass = ($c1.Exit -eq 0) -and ($c2.Exit -eq 0) -and $lsBoth -and ($rm.Exit -eq 0) -and $gone -and $noJunk
  Rec $id "tag ls lists, tag rm deletes, bare name still creates" $pass "create-exit=$($c1.Exit) bare-create-exit=$($c2.Exit) ls-exit=$($ls.Exit) ls-shows-v1-v2=$lsBoth rm-exit=$($rm.Exit) v1-gone-v2-kept=$gone no-tag-named-rm-or-ls=$noJunk"
}

# CHK41 - stash show -p is refused with its own message (d9a8ce0e), not a stub that exits 0.
function Check-41-StashShowPatchRefused {
  $id = "CHK41-stash-show-patch-refused"
  if (-not (ShouldRun $id)) { return }
  $repo = New-SandboxRepo "c41-stash-patch" $Phase
  New-QaTextCommit $repo "t.txt" "base`n" "base"
  [IO.File]::WriteAllText((Join-Path $repo "t.txt"), "changed`n")
  $st = Invoke-MG $repo @("stash", "push") $Phase
  $plain = Invoke-MG $repo @("stash", "show") $Phase
  $p = Invoke-MG $repo @("stash", "show", "-p") $Phase
  $says = $p.Out -match "stash show --patch is not supported yet"
  $stub = $p.Out -match "(?i)coming soon"
  $pass = ($st.Exit -eq 0) -and ($plain.Exit -eq 0) -and ($p.Exit -ne 0) -and $says -and (-not $stub)
  Rec $id "stash show -p" $pass "stash-exit=$($st.Exit) plain-show-exit=$($plain.Exit) patch-exit=$($p.Exit) (must be nonzero) says-not-supported-yet=$says coming-soon-stub=$stub"
}

# ============================================================================
# Run everything
# ============================================================================
Write-QaLog $Phase "=== 05_branching start (Only='$Only') ==="

Check-01-RebaseKeepsBaseFiles
Check-02-RebaseConflictDetected
Check-03-CherryPickKeepsUnrelatedFiles
Check-04-CherryPickConflictRealContent
Check-05-PullRebaseKeepsLocalCommit
Check-06-PullRebaseFastForwardClean
Check-07-MergeConflictBinaryNoMarkers
Check-08-MergeAbortRestoresWorktree
Check-09-MergeAbortClearsPhantomIndex
Check-10-MergeContinueCompletes
Check-11-SwitchRefusesDirtyTree
Check-12-SwitchForceOverwritesCleanly
Check-13-StashRoundtripPlain
Check-14-StashRoundtripAfterPhantomIndex
Check-15-RevertConflictNonzeroExit
Check-16-RevertConflictPhantomIndexClears
Check-17-FsckCountsPackedObjects
Check-18-FsckDetectsPackCorruption
Check-19-BisectNoPrematureComplete
Check-20-PushRepairHealsPoisonedRemote
Check-21-CherryPickEmptyRefused
Check-22-RevertEmptyRefused
Check-23-RebaseDropsEmpty
Check-24-RebaseKeepEmptyKept
Check-25-StatusAfterSoftReset
Check-26-StatusStatCacheSeesEdits
Check-27-ForceWithLeaseRefusesStaleLease
Check-39-ForceWithLeaseAllOrNothing
Check-28-CloneOfTwoBranchesPassesFsck
Check-29-PullConflictStopsLikeMerge
Check-30-CherryPickOntoCopiesWithoutSwitch
Check-31-CherryPickOntoRefusals
Check-32-RebaseUpstreamBranch
Check-33-RebaseRefusesBeforeSwitch
Check-34-LogRanges
Check-35-DiffPatchTextHunks
Check-36-DiffPatchBinaryNoHunks
Check-37-RestorePerFileDiscard
Check-38-ShowOutputAtomicCreatesFolders
Check-40-ShorthandVerbsTag
Check-41-StashShowPatchRefused

Matrix-ResetSoftMixedHard
Matrix-Revert
Matrix-Stash
Matrix-SwitchDirty
Matrix-MergeNoFF
Matrix-CherryPick
Matrix-Rebase

Write-QaLog $Phase "=== 05_branching done: overall=$(if ($script:AllPass) { 'PASS' } else { 'FAIL' }) ==="
# Teardown: reclaim this phase's own work/ scratch so a long campaign cannot run the
# volume out of space. work/ ONLY - logs/ and fixtures-synthetic/ are never touched.
Invoke-QaTeardown $Phase @("c[0-9][0-9]-*")

Exit-QaPhase $Phase (-not $script:AllPass)
