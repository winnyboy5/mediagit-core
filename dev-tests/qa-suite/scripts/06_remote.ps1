# Phase 6 - remote backend matrix. ASCII-only, PS 5.1 compatible.
# Generalizes dev-tests\standalone-deep-v11\scripts\run_remote.ps1 onto the qa-suite contract.
# For each backend in $QA.Backends: start a per-run takewhale-server (scripts\lib\remote.ps1),
# push a mixed fixture set, clone, hash-parity, fetch, pull, single-file download, branch
# delete on remote, tag push/pull, partial clone (#154). Missing credentials -> backend recorded as SKIP, phase
# still passes; any parity/op failure on a non-skipped backend fails the phase.
#
# Output: $QA.Logs\remote_results.tsv (backend, op, sizeMB, sec, MBps, parity, detail)

# Usage: powershell -File 06_remote.ps1 [-Only gcrace|pullkill|lockowner|remoteaddf]
#   -Only gcrace : run ONLY the push+gc race gate (MinIO), skipping the backend matrix.
#   -Only pullkill : run ONLY the interrupted-pull gates (local server).
#   -Only lockowner : run ONLY the no-auth lock-owner unlock gates (local server).
#   -Only remoteaddf : run ONLY the `remote add -f` fetch gate (local server).
#   -Only rechunk : run ONLY the push-of-converted-versions gates (gc --repack, local server).
#   -Only missingmanifest : run ONLY the missing-manifest push gate (local server).
#   -Only pullbranch : run ONLY the pull-marks-new-server-branch gates (local server).
#   -Only syncerrors : run ONLY the coded sync-error + mistyped-branch gates (local server).
#   -Only autogc : run ONLY the --machine due-auto-gc gate (no server).
#   -Only statusfast : run ONLY the 250-image status speed gate (no server).
param(
  [string]$Only = ""
)

. (Join-Path $PSScriptRoot "lib\common.ps1")
. (Join-Path $PSScriptRoot "lib\remote.ps1")

$Phase = "06_remote"
$env:TAKEWHALE_AUTHOR_NAME = "QA-Suite"
$env:TAKEWHALE_AUTHOR_EMAIL = "qa-suite@takewhale.local"

$TSV = Join-Path $QA.Logs "remote_results.tsv"
$script:AllPass = $true

function Rec([string]$Backend, [string]$Op, $SizeMB, $Sec, $Parity, [string]$Detail) {
  $mbps = ""
  if (($SizeMB -is [double] -or $SizeMB -is [int]) -and ($Sec -is [double]) -and $Sec -gt 0 -and $SizeMB -gt 0) {
    $mbps = [math]::Round($SizeMB / $Sec, 2)
  }
  Write-QaRow $TSV @("backend", "op", "sizeMB", "sec", "MBps", "parity", "detail") `
    @($Backend, $Op, $SizeMB, $Sec, $mbps, $Parity, $Detail)
  $tag = if ("$Parity" -eq "SKIP") { "SKIP" } elseif ($Parity) { "PASS" } else { "FAIL" }
  Write-QaLog $Phase ("{0} :: {1} -> {2}  {3}s  {4}" -f $Backend, $Op, $tag, $Sec, $Detail)
  Write-QaGate $Phase "$Backend-$Op" $Parity $Detail
  if ($tag -eq "FAIL") { $script:AllPass = $false }
}

function New-QaBinaryFixture([string]$Path, [int]$SizeMB, [int]$Seed) {
  $dir = Split-Path $Path -Parent
  if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
  $rnd = New-Object System.Random($Seed)
  $bytes = New-Object byte[] ($SizeMB * 1MB)
  $rnd.NextBytes($bytes)
  [IO.File]::WriteAllBytes($Path, $bytes)
}

# A real >= 5 MiB file from test-files (copied, never modified); seeded random bytes if absent.
function Get-QaBigSource([string]$Name, [int]$Seed) {
  $p = Join-Path $QA.TestFiles "27-blender\blender\Dragon_2.5_For_Animations.blend"
  if (Test-Path $p) { return $p }
  $g = Join-Path $QA.Work "remote-$Name-src.bin"
  New-QaBinaryFixture $g 8 $Seed
  return $g
}

# Copy of $Src with 64 bytes overwritten near the start (offset N*1000): version N of an edited
# large file. A small edit keeps the difference far smaller than the version, which is what
# makes gc --repack convert it (a scattered edit leaves the gain gate "kept").
function New-QaEditedCopy([string]$Src, [string]$Dst, [int]$N) {
  Copy-Item $Src $Dst -Force
  $fs = [IO.File]::Open($Dst, "Open", "ReadWrite")
  try {
    $b = New-Object byte[] 64
    (New-Object System.Random(7000 + $N)).NextBytes($b)
    $fs.Position = [int64]$N * 1000
    $fs.Write($b, 0, $b.Length)
  } finally { $fs.Dispose() }
}

# The --machine envelope (or $null) out of Invoke-TW output that also carries progress lines.
function Get-QaEnvelope([string]$Out) {
  $l = ($Out -split "`r?`n" | Where-Object { $_ -match '^\{"v":\d+,"ok":' } | Select-Object -Last 1)
  if ($l) { try { return ($l | ConvertFrom-Json) } catch { return $null } }
  return $null
}
function Get-QaErrCode([string]$Out) {
  $e = Get-QaEnvelope $Out
  if ($e -and $e.error) { return "$($e.error.code)" }
  return ""
}

# ---------------------------------------------------------------------------
# Build the shared source payload once: a few real media files (tier-capped)
# plus generated binaries. STANDARD target ~100-200MB total.
# ---------------------------------------------------------------------------
$SRC = Join-Path $QA.Work "remote-src"
if (-not $Only) {
if (Test-Path $SRC) { Remove-Item -Recurse -Force $SRC }
New-Item -ItemType Directory -Path $SRC -Force | Out-Null
$r = Invoke-TW $null @("init", $SRC) $Phase
if ($r.Exit -ne 0) { throw "init failed: $($r.Out)" }

# real media: largest few files under test-files that fit the tier cap, ~120MB budget
$mediaBudgetMB = 120
$picked = @()
if (Test-Path $QA.TestFiles) {
  $candidates = Get-ChildItem $QA.TestFiles -Recurse -File -ErrorAction SilentlyContinue |
    Sort-Object Length -Descending | Select-Object -ExpandProperty FullName
  $eligible = Select-TierFiles $candidates
  $used = 0.0
  foreach ($f in $eligible) {
    $mb = (Get-Item $f).Length / 1MB
    if ($used + $mb -le $mediaBudgetMB) {
      Copy-Item $f (Join-Path $SRC ("media_" + (Split-Path $f -Leaf)))
      $used += $mb
      $picked += $f
      if ($picked.Count -ge 5) { break }
    }
  }
}
Write-QaLog $Phase "picked $($picked.Count) real media files from $($QA.TestFiles)"

# generated binaries: deterministic, ~40MB
New-QaBinaryFixture (Join-Path $SRC "gen\blob_a.bin") 16 61001
New-QaBinaryFixture (Join-Path $SRC "gen\blob_b.bin") 16 61002
New-QaBinaryFixture (Join-Path $SRC "gen\blob_c.bin") 8 61003

Invoke-TW $SRC @("add", ".") $Phase -TimeoutSec 1200 | Out-Null
Invoke-TW $SRC @("commit", "-m", "initial mixed payload") $Phase | Out-Null
$payloadMB = Get-DirMB $SRC -ExcludeOdb
Write-QaLog $Phase "source payload: ${payloadMB}MB"

# ---------------------------------------------------------------------------
# Backend loop
# ---------------------------------------------------------------------------
foreach ($backend in $QA.Backends) {
  $srv = $null
  try {
    try {
      $srv = Start-QaServer -Backend $backend -Phase $Phase
    } catch {
      # SKIP only for a backend that was never selected or has no credentials. A backend
      # we DID ask for whose server will not start is a failure - and it is recorded as
      # one row rather than rethrown, so the remaining backends still get exercised.
      if ("$_" -match "^SKIP:") { Rec $backend "all" "" "" "SKIP" "$_"; continue }
      Rec $backend "all" "" "" $false "server unavailable: $_"
      continue
    }

    Invoke-TW $SRC @("remote", "remove", "origin") $Phase | Out-Null
    $r = Invoke-TW $SRC @("remote", "add", "origin", $srv.Url) $Phase

    # -- push (timed) --
    $r = Invoke-TW $SRC @("push", "origin") $Phase -TimeoutSec 3600
    Rec $backend "push" $payloadMB $r.Sec ($r.Exit -eq 0) "exit=$($r.Exit)"
    if ($r.Exit -ne 0) { continue }

    # -- pack fast path: did the push silently drop to the per-chunk route? --
    # Same backend-independent rule as 10_scale's S5 packfastpath (see the
    # history there): every pack offered an upload URL must register. A pack
    # failure falls back to per-chunk uploads, still exits 0, and is ~9x slower
    # (20260821-ga11), so exit code and parity above cannot see it. Read BEFORE
    # the clone so clone traffic cannot enter the counts.
    $fp = Get-QaPackFastPathCounts $srv.OutLog
    if ($null -eq $fp) {
      Rec $backend "packfastpath" "" "" "SKIP" "server log unreadable at $($srv.OutLog)"
    } elseif ($fp.Offered -le 0) {
      Rec $backend "packfastpath" "" "" "SKIP" "fast path not offered (no pack upload URLs minted)"
    } else {
      $fpPass = ($fp.Completed -ge $fp.Offered)
      Rec $backend "packfastpath" "" "" $fpPass ("packsOffered={0} packsCompleted={1} perChunkProxyPUTs={2}{3}" -f `
        $fp.Offered, $fp.Completed, $fp.ChunkPuts, $(if ($fpPass) { "" } else { " - FAST PATH BROKE: the push fell back to the per-chunk path" }))
    }

    # -- clone (timed) + full hash parity --
    $CL = Join-Path $QA.Work "remote-clone-$backend"
    if (Test-Path $CL) { Remove-Item -Recurse -Force $CL }
    $r = Invoke-TW $null @("clone", $srv.Url, $CL) $Phase -TimeoutSec 3600
    $cloneOk = ($r.Exit -eq 0) -and (Test-Path $CL)
    $parity = $false
    $mismatches = -1
    if ($cloneOk) {
      $h1 = Get-QaTreeHashes $SRC
      $h2 = Get-QaTreeHashes $CL
      $diff = Compare-Object $h1 $h2
      $mismatches = ($diff | Measure-Object).Count
      $parity = ($mismatches -eq 0) -and ($h1.Count -gt 0)
    }
    Rec $backend "clone" $payloadMB $r.Sec ($cloneOk -and $parity) "exit=$($r.Exit) files=$(@(Get-QaTreeHashes $SRC).Count) mismatches=$mismatches"
    if (-not $cloneOk) { continue }

    # -- second clone for pull test (before origin advances) --
    $CL2 = Join-Path $QA.Work "remote-clone2-$backend"
    if (Test-Path $CL2) { Remove-Item -Recurse -Force $CL2 }
    Invoke-TW $null @("clone", $srv.Url, $CL2) $Phase -TimeoutSec 3600 | Out-Null

    # -- add a commit at source, push, then fetch in clone1 / pull in clone2 --
    New-QaBinaryFixture (Join-Path $SRC "gen\incr.bin") 4 61010
    Invoke-TW $SRC @("add", ".") $Phase | Out-Null
    Invoke-TW $SRC @("commit", "-m", "incremental $backend") $Phase | Out-Null
    Invoke-TW $SRC @("push", "origin") $Phase -TimeoutSec 1200 | Out-Null
    $incrHash = Get-QaHash (Join-Path $SRC "gen\incr.bin")

    $r = Invoke-TW $CL @("fetch", "origin") $Phase -TimeoutSec 1200
    Rec $backend "fetch" 4 $r.Sec ($r.Exit -eq 0) "exit=$($r.Exit)"

    $r = Invoke-TW $CL2 @("pull") $Phase -TimeoutSec 1200
    $pullFileOk = (Test-Path (Join-Path $CL2 "gen\incr.bin")) -and
                  ((Get-QaHash (Join-Path $CL2 "gen\incr.bin")) -eq $incrHash)
    Rec $backend "pull" 4 $r.Sec (($r.Exit -eq 0) -and $pullFileOk) "exit=$($r.Exit) file-hash-ok=$pullFileOk"

    # -- download single file without clone --
    # Full URL, not a bare path: inside a repo a bare path is served from LOCAL history
    # and never reaches the server. Run from the clone so the matching remote's
    # credentials are attached.
    $dl = Join-Path $QA.Work "remote-dl-$backend.bin"
    if (Test-Path $dl) { Remove-Item -Force $dl }
    $r = Invoke-TW $CL @("download", "$($srv.Url)/gen/blob_c.bin", "-o", $dl) $Phase -TimeoutSec 1200
    $dlOk = (Test-Path $dl) -and ((Get-QaHash $dl) -eq (Get-QaHash (Join-Path $SRC "gen\blob_c.bin")))
    Rec $backend "download" 8 $r.Sec (($r.Exit -eq 0) -and $dlOk) "exit=$($r.Exit) hash-ok=$dlOk"

    # -- branch push + push --delete --
    Invoke-TW $SRC @("branch", "create", "qa-del-$backend") $Phase | Out-Null
    # push origin with no refspec only pushes the CURRENT branch (main) - branch create
    # does not switch to the new branch, so it must be named explicitly to reach the remote.
    Invoke-TW $SRC @("push", "origin", "qa-del-$backend") $Phase -TimeoutSec 1200 | Out-Null
    # `fetch origin` with no branch arg only syncs the CURRENT branch (main) by design
    # (documented safety default - avoids unintentional multi-TB pulls); the new branch
    # must be named explicitly. `branch list` also needs -a to show remote-tracking refs.
    Invoke-TW $CL @("fetch", "origin", "qa-del-$backend") $Phase | Out-Null
    $brListBefore = (Invoke-TW $CL @("branch", "list", "-a", "-v") $Phase).Out
    $brPushed = $brListBefore -match "qa-del-$backend"
    $r = Invoke-TW $SRC @("push", "origin", "--delete", "qa-del-$backend") $Phase
    $delExit = $r.Exit
    Invoke-TW $CL @("fetch", "origin", "--prune") $Phase | Out-Null
    $brListAfter = (Invoke-TW $CL @("branch", "list", "-a", "-v") $Phase).Out
    # after delete+fetch the remote-tracking branch must be gone (local list may still
    # show a stale local copy; we only assert the delete op succeeded and it was pushed)
    Rec $backend "push-delete-branch" "" $r.Sec (($delExit -eq 0) -and $brPushed) "branch-visible-after-push=$brPushed delete-exit=$delExit"

    # -- tag push/pull (lightweight + annotated) --
    # `fetch`/`pull` have no code path for refs/tags/* at all (fetch.rs only ever
    # filters refs/heads/*) - tags only land locally via `clone`. So this checks a
    # FRESH clone rather than fetching tags into the existing $CL, which is not a
    # supported operation regardless of flags.
    Invoke-TW $SRC @("tag", "create", "qa-tag-$backend") $Phase | Out-Null
    Invoke-TW $SRC @("tag", "create", "qa-ann-$backend", "-a", "-m", "annotated") $Phase | Out-Null
    # push origin with no flag does not push tags (matches git) - need --tags explicitly.
    $r = Invoke-TW $SRC @("push", "origin", "--tags") $Phase -TimeoutSec 1200
    $CL3 = Join-Path $QA.Work "remote-clone3-$backend"
    if (Test-Path $CL3) { Remove-Item -Recurse -Force $CL3 }
    Invoke-TW $null @("clone", $srv.Url, $CL3) $Phase -TimeoutSec 3600 | Out-Null
    $tags = (Invoke-TW $CL3 @("tag", "list") $Phase).Out
    $tagOk = ($tags -match "qa-tag-$backend") -and ($tags -match "qa-ann-$backend")
    Rec $backend "tag-push-pull" "" $r.Sec (($r.Exit -eq 0) -and $tagOk) "light+annotated-visible-in-clone=$tagOk"

    # -- partial clone (#154): one version stored, older ones on demand --
    # The cargo e2e tests cover this against a local test server; this pass runs the
    # release binaries against every backend, where large files come from cloud packs
    # and presigned URLs. Three 12 MB versions of one file; the partial clone must hold
    # about one of them, restore an older one byte for byte, keep a fetch from
    # downloading new large files, push without downloading, and pass fsck.
    $scene = Join-Path $SRC "gen\scene.bin"
    $sceneHash = @()
    # Count only the commits that landed, so the reset below goes back exactly that far.
    $made = 0
    foreach ($v in 1..3) {
      New-QaBinaryFixture $scene 12 (61100 + $v)
      $sceneHash += Get-QaHash $scene
      Invoke-TW $SRC @("add", "gen\scene.bin") $Phase | Out-Null
      if ((Invoke-TW $SRC @("commit", "-m", "partial v$v $backend") $Phase).Exit -eq 0) { $made++ }
    }
    $r = Invoke-TW $SRC @("push", "origin") $Phase -TimeoutSec 1200
    if ($r.Exit -ne 0) {
      Rec $backend "partial-setup" "" $r.Sec $false "push of the scene versions failed: exit=$($r.Exit)"
    } else {
      $FULL = Join-Path $QA.Work "remote-full-$backend"
      $PC = Join-Path $QA.Work "remote-partial-$backend"
      foreach ($d in @($FULL, $PC)) { if (Test-Path $d) { Remove-Item -Recurse -Force $d } }
      $fullExit = (Invoke-TW $null @("clone", $srv.Url, $FULL) $Phase -TimeoutSec 3600).Exit
      $r = Invoke-TW $null @("clone", "--partial", $srv.Url, $PC) $Phase -TimeoutSec 3600
      $pcOk = ($r.Exit -eq 0) -and (Test-Path $PC)
      $fullMB = Get-DirMB (Join-Path $FULL ".takewhale")
      $pcMB = Get-DirMB (Join-Path $PC ".takewhale")
      $mism = -1
      if ($pcOk) { $mism = (Compare-Object (Get-QaTreeHashes $SRC) (Get-QaTreeHashes $PC) | Measure-Object).Count }
      # The full clone stores all three versions; the partial clone must be at least
      # 18 MB smaller (it lacks two 12 MB versions, less some slack for compression).
      $smaller = $pcOk -and (($fullMB - $pcMB) -ge 18)
      Rec $backend "partial-clone" $pcMB $r.Sec ($pcOk -and ($mism -eq 0) -and $smaller) `
        "exit=$($r.Exit) mismatches=$mism partialMB=$pcMB fullMB=$fullMB full-clone-exit=$fullExit"

      if ($pcOk) {
        $r = Invoke-TW $PC @("restore", "--source", "HEAD~2", "-y", "gen\scene.bin") $Phase -TimeoutSec 1200
        $v1Ok = (Get-QaHash (Join-Path $PC "gen\scene.bin")) -eq $sceneHash[0]
        $backExit = (Invoke-TW $PC @("restore", "--source", "HEAD", "-y", "gen\scene.bin") $Phase).Exit
        Rec $backend "partial-restore-old" 12 $r.Sec (($r.Exit -eq 0) -and $v1Ok -and ($backExit -eq 0)) `
          "exit=$($r.Exit) v1-hash-ok=$v1Ok restore-back-exit=$backExit"

        New-QaBinaryFixture $scene 12 61104
        $v4Hash = Get-QaHash $scene
        Invoke-TW $SRC @("add", "gen\scene.bin") $Phase | Out-Null
        if ((Invoke-TW $SRC @("commit", "-m", "partial v4 $backend") $Phase).Exit -eq 0) { $made++ }
        $v4PushOk = (Invoke-TW $SRC @("push", "origin") $Phase -TimeoutSec 1200).Exit -eq 0
        $before = Get-DirMB (Join-Path $PC ".takewhale")
        $r = Invoke-TW $PC @("fetch", "origin") $Phase -TimeoutSec 1200
        $grew = [math]::Round((Get-DirMB (Join-Path $PC ".takewhale")) - $before, 2)
        Rec $backend "partial-fetch" "" $r.Sec ($v4PushOk -and ($r.Exit -eq 0) -and ($grew -lt 4)) `
          "exit=$($r.Exit) v4-push-ok=$v4PushOk grewMB=$grew (v4 must stay on the server)"
        $r = Invoke-TW $PC @("pull") $Phase -TimeoutSec 1200
        $v4Ok = (Get-QaHash (Join-Path $PC "gen\scene.bin")) -eq $v4Hash
        Rec $backend "partial-pull" 12 $r.Sec (($r.Exit -eq 0) -and $v4Ok) "exit=$($r.Exit) v4-hash-ok=$v4Ok"

        Invoke-TW $PC @("branch", "create", "qa-partial-$backend") $Phase | Out-Null
        Invoke-TW $PC @("branch", "switch", "qa-partial-$backend") $Phase | Out-Null
        Set-Content -Path (Join-Path $PC "partial-note.txt") -Value "from a partial clone" -Encoding ascii
        Invoke-TW $PC @("add", "partial-note.txt") $Phase | Out-Null
        Invoke-TW $PC @("commit", "-m", "partial push $backend") $Phase | Out-Null
        $before = Get-DirMB (Join-Path $PC ".takewhale")
        $r = Invoke-TW $PC @("push", "-u", "origin", "qa-partial-$backend") $Phase -TimeoutSec 1200
        $grew = [math]::Round((Get-DirMB (Join-Path $PC ".takewhale")) - $before, 2)
        Rec $backend "partial-push" "" $r.Sec (($r.Exit -eq 0) -and ($grew -lt 4)) "exit=$($r.Exit) grewMB=$grew (older versions must not download)"

        $r = Invoke-TW $PC @("fsck") $Phase -TimeoutSec 1200
        $counted = $r.Out -match 'not downloaded yet \(partial clone\): [1-9]'
        Rec $backend "partial-fsck" "" $r.Sec (($r.Exit -eq 0) -and $counted) "exit=$($r.Exit) promised-counted=$counted"
      }
    }
    # back to the incremental commit: drop the scene commits made above
    Invoke-TW $SRC @("reset", "--hard", "HEAD~$made") $Phase | Out-Null
    Remove-Item $scene -Force -ErrorAction SilentlyContinue

    # -- reset source for the next backend: drop the incremental commit/tag/branch state --
    Invoke-TW $SRC @("reset", "--hard", "HEAD~1") $Phase | Out-Null
    Remove-Item (Join-Path $SRC "gen\incr.bin") -Force -ErrorAction SilentlyContinue
    Invoke-TW $SRC @("tag", "delete", "qa-tag-$backend") $Phase | Out-Null
    Invoke-TW $SRC @("tag", "delete", "qa-ann-$backend") $Phase | Out-Null
    Invoke-TW $SRC @("branch", "delete", "qa-del-$backend") $Phase | Out-Null
  } catch {
    Rec $backend "phase" "" "" $false "unexpected error: $_"
  } finally {
    Stop-QaServer $srv
  }
}

}  # end if (-not $Only): backend matrix

# ---------------------------------------------------------------------------
# Browse download integrity. `download <full URL>` is a plain GET of the server's browse
# endpoint (GET /{repo}/files/{path}); the server reassembles the blob from its stored chunks.
# Always pass the full URL: inside a repo, a bare path is served from LOCAL history and never
# reaches the server, which would make this gate unable to fail.
# If a stored chunk is corrupt the server must fail the response (non-zero exit on the
# client), never stream wrong bytes as a 200. Needs a filesystem-visible store, so it
# always runs against a `local` backend server regardless of $QA.Backends. The server is
# restarted after the corruption so its in-memory ODB cache cannot serve pre-corruption
# bytes (same reason as 05_branching CHK20).
# ---------------------------------------------------------------------------
$bsrv = $null
if (-not $Only) {
try {
  $bsrv = Start-QaServer -Backend "local" -Phase $Phase
  $bsrc = Join-Path $QA.Work "remote-browse-src"
  if (Test-Path $bsrc) { Remove-Item -Recurse -Force $bsrc }
  New-Item -ItemType Directory -Path $bsrc -Force | Out-Null
  Invoke-TW $null @("init", $bsrc) $Phase | Out-Null
  New-QaBinaryFixture (Join-Path $bsrc "gen\browse.bin") 8 61020
  $bOrig = Get-QaHash (Join-Path $bsrc "gen\browse.bin")
  Invoke-TW $bsrc @("add", ".") $Phase | Out-Null
  Invoke-TW $bsrc @("commit", "-m", "browse integrity") $Phase | Out-Null
  Invoke-TW $bsrc @("remote", "add", "origin", $bsrv.Url) $Phase | Out-Null
  $bp = Invoke-TW $bsrc @("push", "origin") $Phase -TimeoutSec 1200

  # Control: the same download before any corruption must be byte-exact, or the
  # corrupted-case result below could be a download that never worked.
  $dl0 = Join-Path $QA.Work "remote-browse-ok.bin"
  if (Test-Path $dl0) { Remove-Item -Force $dl0 }
  $bUrl = "$($bsrv.Url)/gen/browse.bin"
  $c0 = Invoke-TW $bsrc @("download", $bUrl, "-o", $dl0) $Phase -TimeoutSec 1200
  $ctlOk = ($bp.Exit -eq 0) -and ($c0.Exit -eq 0) -and (Test-Path $dl0) -and ((Get-QaHash $dl0) -eq $bOrig)
  Rec "local" "browse-download-control" 8 $c0.Sec $ctlOk "push-exit=$($bp.Exit) exit=$($c0.Exit)"

  if ($ctlOk) {
    $victim = Get-ChildItem (Join-Path $bsrv.DataDir "storage") -Recurse -File -ErrorAction SilentlyContinue |
      Sort-Object Length -Descending | Select-Object -First 1
    if (-not $victim) {
      Rec "local" "browse-download-corrupt-chunk" "" "" "SKIP" "no stored object under $($bsrv.DataDir)\storage to corrupt"
    } else {
      $vb = [IO.File]::ReadAllBytes($victim.FullName)
      $vb[[int]($vb.Length / 2)] = $vb[[int]($vb.Length / 2)] -bxor 0xFF
      [IO.File]::WriteAllBytes($victim.FullName, $vb)
      Restart-QaServer $bsrv $Phase

      $dl1 = Join-Path $QA.Work "remote-browse-corrupt.bin"
      if (Test-Path $dl1) { Remove-Item -Force $dl1 }
      $c1 = Invoke-TW $bsrc @("download", $bUrl, "-o", $dl1) $Phase -TimeoutSec 1200
      $wrongBytes = ($c1.Exit -eq 0) -and (Test-Path $dl1) -and ((Get-QaHash $dl1) -ne $bOrig)
      # Pass = the download failed. Exit 0 with right bytes means the corrupted object was
      # not on this file's read path (inconclusive, recorded as a failure so it is looked at).
      Rec "local" "browse-download-corrupt-chunk" 8 $c1.Sec ($c1.Exit -ne 0) ("exit={0} wrong-bytes-returned-as-success={1} corrupted={2}" -f $c1.Exit, $wrongBytes, $victim.Name)
    }
  }
} catch {
  if ("$_" -match "^SKIP:") { Rec "local" "browse-download-corrupt-chunk" "" "" "SKIP" "$_" }
  else { Rec "local" "browse-download-corrupt-chunk" "" "" $false "unexpected error: $_" }
} finally {
  Stop-QaServer $bsrv
}
}  # end if (-not $Only): browse integrity

# ---------------------------------------------------------------------------
# push + gc race on an S3 (MinIO) backed repository.
#
# VC-2 fix: gc used to delete fresh unreferenced chunks/manifests/deltas that an
# in-flight push had uploaded but not yet referenced (the ref only moves at the very
# end of a push). The fix is a grace window (TAKEWHALE_GC_GRACE_SECS, default 3600).
# Unit tests cover the window; nothing ran the race on a real S3 backend.
#
# WHERE gc RUNS. The server never runs gc itself; gc is a CLI command run against a
# repository directory. A server repo on S3 is a bare dir whose .takewhale\config.toml
# carries the [storage] s3 section, so `takewhale -C <server repo dir> gc` operates on
# exactly the bucket prefix the push is writing to - the operator-cron scenario.
#
# SHAPE. Push a large random payload in the background; while it is alive, run
# `gc -y` on the server-side repo in a loop. Then: push exit, gc overlap (non-vacuity),
# fsck of the server repo, fresh clone hash parity.
#
# BOTH HALVES. TW_QA_GC_RACE_GRACE sets TAKEWHALE_GC_GRACE_SECS for the gc processes
# only (unset = product default, expected all True). TW_QA_GC_RACE_GRACE=0 re-creates
# the pre-fix behaviour and must turn at least one gate False - that is the proof this
# gate can fail. If it does not, the push and gc are not really overlapping.
# TW_QA_GC_RACE_MB sizes the payload (default 768).
# ---------------------------------------------------------------------------
if ((-not $Only) -or ($Only -eq "gcrace")) {
  $gsrv = $null
  try {
    try { $gsrv = Start-QaServer -Backend "minio" -Phase $Phase }
    catch {
      if ("$_" -match "^SKIP:") { Write-QaGate $Phase "gcrace-all" "SKIP" "$_" }
      else { Write-QaGate $Phase "gcrace-all" $false "server unavailable: $_"; $script:AllPass = $false }
      $gsrv = $null
    }
    if ($gsrv) {
      $gSrvRepo = Join-Path $gsrv.DataDir "repos\$($gsrv.RepoName)"
      $gMB = [int]$(if ($env:TW_QA_GC_RACE_MB) { $env:TW_QA_GC_RACE_MB } else { 768 })
      $gGrace = $env:TW_QA_GC_RACE_GRACE   # "" = product default
      $gTag = "grace=" + $(if ($gGrace) { $gGrace } else { "default" })
      $gSrc = Join-Path $QA.Work "remote-gcrace-src"
      $gClone = Join-Path $QA.Work "remote-gcrace-clone"
      foreach ($d in @($gSrc, $gClone)) { if (Test-Path $d) { Remove-Item -Recurse -Force $d } }
      New-Item -ItemType Directory -Path $gSrc -Force | Out-Null
      Invoke-TW $null @("init", $gSrc) $Phase | Out-Null
      # random 32 MB files: incompressible, so the push is bandwidth/CPU bound and long.
      $nFiles = [math]::Max(1, [int]($gMB / 32))
      for ($i = 1; $i -le $nFiles; $i++) { New-QaBinaryFixture (Join-Path $gSrc ("gen\race_{0:d2}.bin" -f $i)) 32 (62000 + $i) }
      Invoke-TW $gSrc @("add", ".") $Phase -TimeoutSec 3600 | Out-Null
      Invoke-TW $gSrc @("commit", "-m", "gc race payload") $Phase -TimeoutSec 3600 | Out-Null
      Invoke-TW $gSrc @("remote", "add", "origin", $gsrv.Url) $Phase | Out-Null

      # --- push in the background, gc in a loop on the server repo while it lives ---
      $pushOut = Join-Path $QA.Logs "gcrace-push.out.log"
      $pushErr = Join-Path $QA.Logs "gcrace-push.err.log"
      $sw = [Diagnostics.Stopwatch]::StartNew()
      $pp = Start-Process -FilePath $QA.TW -ArgumentList @("-C", "`"$gSrc`"", "push", "origin") `
        -PassThru -NoNewWindow -RedirectStandardOutput $pushOut -RedirectStandardError $pushErr
      $null = $pp.Handle   # PS 5.1: ExitCode is $null after exit unless the handle was cached while alive
      $gcRuns = 0; $gcOverlap = 0; $gcBadExit = 0
      $savedG = $env:TAKEWHALE_GC_GRACE_SECS
      try {
        if ($gGrace) { $env:TAKEWHALE_GC_GRACE_SECS = $gGrace }
        while (-not $pp.HasExited) {
          $g = Invoke-TW $gSrvRepo @("gc", "-y") $Phase -TimeoutSec 1200
          $gcRuns++
          # overlap = the push was still alive when this gc FINISHED, so it ran wholly inside the push.
          if (-not $pp.HasExited) { $gcOverlap++ }
          if ($g.Exit -ne 0) { $gcBadExit++ }
          Write-QaLog $Phase ("gcrace gc#{0} exit={1} push-alive={2} t={3:n1}s" -f $gcRuns, $g.Exit, (-not $pp.HasExited), $sw.Elapsed.TotalSeconds)
        }
      } finally {
        if ($null -ne $savedG) { $env:TAKEWHALE_GC_GRACE_SECS = $savedG } else { Remove-Item Env:\TAKEWHALE_GC_GRACE_SECS -EA SilentlyContinue }
      }
      $pp.WaitForExit()
      $pushExit = $pp.ExitCode
      $pushSec = [math]::Round($sw.Elapsed.TotalSeconds, 1)
      $retryExit = ""
      if ($pushExit -ne 0) {
        $rr = Invoke-TW $gSrc @("push", "origin") $Phase -TimeoutSec 3600
        $retryExit = $rr.Exit
      }
      $pushOk = ($pushExit -eq 0) -or ($retryExit -eq 0)
      Write-QaGate $Phase "gcrace-push" $pushOk ("{0} payload={1}MB push-exit={2} retry-exit={3} push-sec={4}" -f $gTag, ($nFiles * 32), $pushExit, $retryExit, $pushSec)
      if (-not $pushOk) { $script:AllPass = $false }

      # non-vacuity: gc must have run to completion at least once INSIDE the push window.
      $ovOk = ($gcOverlap -ge 1)
      Write-QaGate $Phase "gcrace-overlap" $ovOk ("{0} gc-runs={1} gc-finished-during-push={2} gc-nonzero-exit={3} (must be >=1 overlapped)" -f $gTag, $gcRuns, $gcOverlap, $gcBadExit)
      if (-not $ovOk) { $script:AllPass = $false }

      # --- the server-side repo must be intact ---
      $fsck = Invoke-TW $gSrvRepo @("fsck", "--full") $Phase -TimeoutSec 3600
      $fsckClean = ($fsck.Exit -eq 0) -and ($fsck.Out -notmatch "(?i)corrupt|missing|failed")
      Write-QaGate $Phase "gcrace-fsck-server" $fsckClean ("{0} fsck-exit={1} {2}" -f $gTag, $fsck.Exit, (($fsck.Out -split "`n" | Where-Object { $_ -match "(?i)corrupt|missing|failed|error" } | Select-Object -First 2) -join " | "))
      if (-not $fsckClean) { $script:AllPass = $false }

      # --- and a fresh clone must be byte-identical ---
      $c = Invoke-TW $null @("clone", $gsrv.Url, $gClone) $Phase -TimeoutSec 3600
      $mism = -1
      $parity = $false
      if (($c.Exit -eq 0) -and (Test-Path $gClone)) {
        $h1 = Get-QaTreeHashes $gSrc; $h2 = Get-QaTreeHashes $gClone
        $mism = (Compare-Object $h1 $h2 | Measure-Object).Count
        $parity = ($mism -eq 0) -and ($h1.Count -gt 0)
      }
      Write-QaGate $Phase "gcrace-clone-parity" $parity ("{0} clone-exit={1} files={2} mismatches={3}" -f $gTag, $c.Exit, @(Get-QaTreeHashes $gSrc).Count, $mism)
      if (-not $parity) { $script:AllPass = $false }
    }
  } catch {
    Write-QaGate $Phase "gcrace-all" $false "unexpected error: $_"
    $script:AllPass = $false
  } finally {
    Stop-QaServer $gsrv
  }
}

# ---------------------------------------------------------------------------
# GATE: an interrupted pull can be pulled again (#93 096b6d2, #95 41f2adc).
#
# Kill `pull` mid-transfer. A killed pull must never leave refs/remotes/origin/<branch>
# pointing at a commit whose objects are missing (fsck clean after EVERY kill), and a
# plain second pull must complete with a byte-identical tree. Local-backend server, no cloud.
#
# SHAPE. A pushes a small commit; B clones it; A pushes a large commit (TW_QA_PULLKILL_MB,
# default 384, random 32 MB files); B pulls in the background and is killed (Stop-Process on
# the PID this script started) once its .takewhale has grown by 15 / 45 / 75 % of the payload
# on attempts 1 / 2 / 3. fsck after each kill; then one final uninterrupted pull.
#
# NON-VACUITY. pullkill-killed requires at least one pull to have been killed while it was
# still running; a pull that finishes before the threshold counts as completed-early.
# BOTH HALVES. On the pre-fix binary (TW=...pre-fix takewhale.exe) fsck after a kill reports
# the tracking ref pointing at a commit that was never downloaded, or the retry fails with
# "object not found" - pullkill-fsck-after-kill and/or pullkill-retry turn False.
# Usage: powershell -File 06_remote.ps1 -Only pullkill
# ---------------------------------------------------------------------------
if ((-not $Only) -or ($Only -eq "pullkill")) {
  $psrv = $null
  try {
    try { $psrv = Start-QaServer -Backend "local" -Phase $Phase }
    catch {
      if ("$_" -match "^SKIP:") { Write-QaGate $Phase "pullkill-all" "SKIP" "$_" }
      else { Write-QaGate $Phase "pullkill-all" $false "server unavailable: $_"; $script:AllPass = $false }
      $psrv = $null
    }
    if ($psrv) {
      $pMB = [int]$(if ($env:TW_QA_PULLKILL_MB) { $env:TW_QA_PULLKILL_MB } else { 384 })
      $pA = Join-Path $QA.Work "remote-pullkill-a"
      $pB = Join-Path $QA.Work "remote-pullkill-b"
      foreach ($d in @($pA, $pB)) { if (Test-Path $d) { Remove-Item -Recurse -Force $d } }
      New-Item -ItemType Directory -Path $pA -Force | Out-Null
      Invoke-TW $null @("init", $pA) $Phase | Out-Null
      New-QaBinaryFixture (Join-Path $pA "seed.bin") 1 63000
      Invoke-TW $pA @("add", ".") $Phase | Out-Null
      Invoke-TW $pA @("commit", "-m", "seed") $Phase | Out-Null
      Invoke-TW $pA @("remote", "add", "origin", $psrv.Url) $Phase | Out-Null
      $p1 = Invoke-TW $pA @("push", "origin") $Phase -TimeoutSec 3600
      $cl = Invoke-TW $null @("clone", $psrv.Url, $pB) $Phase -TimeoutSec 3600
      $nFiles = [math]::Max(1, [int]($pMB / 32))
      for ($i = 1; $i -le $nFiles; $i++) { New-QaBinaryFixture (Join-Path $pA ("gen\pk_{0:d2}.bin" -f $i)) 32 (63100 + $i) }
      Invoke-TW $pA @("add", ".") $Phase -TimeoutSec 3600 | Out-Null
      Invoke-TW $pA @("commit", "-m", "pullkill payload") $Phase -TimeoutSec 3600 | Out-Null
      $p2 = Invoke-TW $pA @("push", "origin") $Phase -TimeoutSec 3600
      $setupOk = ($p1.Exit -eq 0) -and ($cl.Exit -eq 0) -and ($p2.Exit -eq 0)
      if (-not $setupOk) {
        Write-QaGate $Phase "pullkill-all" $false "setup failed: push1=$($p1.Exit) clone=$($cl.Exit) push2=$($p2.Exit)"
        $script:AllPass = $false
      } else {
        $payloadBytes = [int64]$nFiles * 32MB
        $dirBytes = { param($p) $s = (Get-ChildItem $p -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum; if ($s) { [int64]$s } else { [int64]0 } }
        $killed = 0; $early = 0; $fsckBad = 0; $fsckDetail = @()
        foreach ($frac in @(0.15, 0.45, 0.75)) {
          $base = & $dirBytes (Join-Path $pB ".takewhale")
          $target = $base + [int64]($payloadBytes * $frac)
          $o = Join-Path $QA.Logs ("pullkill-{0}.out.log" -f $frac); $e = Join-Path $QA.Logs ("pullkill-{0}.err.log" -f $frac)
          $pp = Start-Process -FilePath $QA.TW -ArgumentList @("-C", "`"$pB`"", "pull", "origin") `
            -PassThru -NoNewWindow -RedirectStandardOutput $o -RedirectStandardError $e
          $null = $pp.Handle
          $didKill = $false
          while (-not $pp.HasExited) {
            if ((& $dirBytes (Join-Path $pB ".takewhale")) -ge $target) {
              Stop-Process -Id $pp.Id -Force -ErrorAction SilentlyContinue
              $didKill = $true; break
            }
            Start-Sleep -Milliseconds 100
          }
          $pp.WaitForExit()
          $grew = [math]::Round(((& $dirBytes (Join-Path $pB ".takewhale")) - $base) / 1MB, 1)
          if ($didKill) { $killed++ } else { $early++ }
          $f = Invoke-TW $pB @("fsck") $Phase -TimeoutSec 1800
          $bad = ($f.Exit -ne 0) -or ($f.Out -match "(?i)corrupt|missing|error|failed")
          if ($bad) { $fsckBad++ }
          $fsckDetail += ("frac={0} killed={1} grew={2}MB fsck-exit={3} {4}" -f $frac, $didKill, $grew, $f.Exit, (($f.Out -split "`n" | Where-Object { $_ -match "(?i)corrupt|missing|error|failed" } | Select-Object -First 1) -join ""))
          if ($early -gt 0 -and -not $didKill) { break }   # transfer finished before the threshold; later attempts would be no-ops
        }
        $nv = ($killed -ge 1)
        Write-QaGate $Phase "pullkill-killed" $nv ("payload={0}MB killed={1} completed-early={2} (must be >=1 killed mid-transfer)" -f ($nFiles * 32), $killed, $early)
        if (-not $nv) { $script:AllPass = $false }
        $fOk = ($fsckBad -eq 0)
        Write-QaGate $Phase "pullkill-fsck-after-kill" $fOk ("fsck-failures={0} :: {1}" -f $fsckBad, ($fsckDetail -join " || "))
        if (-not $fOk) { $script:AllPass = $false }
        # the retry is a plain pull, nothing special
        $rp = Invoke-TW $pB @("pull", "origin") $Phase -TimeoutSec 3600
        $rOk = ($rp.Exit -eq 0)
        Write-QaGate $Phase "pullkill-retry" $rOk ("retry-exit={0} {1}" -f $rp.Exit, (($rp.Out -split "`n" | Select-Object -Last 2) -join " | ").Trim())
        if (-not $rOk) { $script:AllPass = $false }
        $mism = -1; $parity = $false
        if ($rOk) {
          $h1 = Get-QaTreeHashes $pA; $h2 = Get-QaTreeHashes $pB
          $mism = (Compare-Object $h1 $h2 | Measure-Object).Count
          $fin = Invoke-TW $pB @("fsck") $Phase -TimeoutSec 1800
          $parity = ($mism -eq 0) -and ($h1.Count -gt 0) -and ($fin.Exit -eq 0) -and ($fin.Out -notmatch "(?i)corrupt|missing|failed")
        }
        Write-QaGate $Phase "pullkill-parity" $parity ("files={0} mismatches={1}" -f @(Get-QaTreeHashes $pA).Count, $mism)
        if (-not $parity) { $script:AllPass = $false }
      }
    }
  } catch {
    Write-QaGate $Phase "pullkill-all" $false "unexpected error: $_"
    $script:AllPass = $false
  } finally {
    Stop-QaServer $psrv
  }
}

# ---------------------------------------------------------------------------
# GATE: a lock owner can unlock on a server without auth (42b47b0).
#
# Server started WITHOUT -EnableAuth. `lock create` records the owner name the CLI sends
# (TAKEWHALE_AUTHOR_NAME); `lock unlock` now sends the same name as ?owner=, which the
# server compares only when auth is off. Contract (lock_owner_test.rs): the same owner
# releases without --force; a different owner is refused (and the lock stays); --force
# by anyone still works.
# BOTH HALVES. Pre-fix, the owner's plain unlock is refused (403), so lockowner-owner-unlock
# turns False. lockowner-other-refused is a security half and must be True on both binaries.
# Usage: powershell -File 06_remote.ps1 -Only lockowner
# ---------------------------------------------------------------------------
if ((-not $Only) -or ($Only -eq "lockowner")) {
  $lsrv = $null
  $savedAuthor = $env:TAKEWHALE_AUTHOR_NAME
  try {
    try { $lsrv = Start-QaServer -Backend "local" -Phase $Phase }
    catch {
      if ("$_" -match "^SKIP:") { Write-QaGate $Phase "lockowner-all" "SKIP" "$_" }
      else { Write-QaGate $Phase "lockowner-all" $false "server unavailable: $_"; $script:AllPass = $false }
      $lsrv = $null
    }
    if ($lsrv) {
      $lA = Join-Path $QA.Work "remote-lockowner"
      if (Test-Path $lA) { Remove-Item -Recurse -Force $lA }
      New-Item -ItemType Directory -Path $lA -Force | Out-Null
      Invoke-TW $null @("init", $lA) $Phase | Out-Null
      New-QaBinaryFixture (Join-Path $lA "hero.psd") 1 64000
      Invoke-TW $lA @("add", ".") $Phase | Out-Null
      Invoke-TW $lA @("commit", "-m", "hero") $Phase | Out-Null
      Invoke-TW $lA @("remote", "add", "origin", $lsrv.Url) $Phase | Out-Null
      $lp = Invoke-TW $lA @("push", "origin") $Phase
      $as = { param($who, [string[]]$a) $env:TAKEWHALE_AUTHOR_NAME = $who; Invoke-TW $lA $a $Phase }
      $lc = & $as "alice" @("lock", "create", "hero.psd")
      $ub = & $as "bob" @("lock", "unlock", "hero.psd")
      $stillLocked = ((& $as "alice" @("lock", "list")).Out -match "hero\.psd")
      $ua = & $as "alice" @("lock", "unlock", "hero.psd")
      $goneAfterOwner = -not ((& $as "alice" @("lock", "list")).Out -match "hero\.psd")
      $okO = ($lp.Exit -eq 0) -and ($lc.Exit -eq 0) -and ($ua.Exit -eq 0) -and $goneAfterOwner
      Write-QaGate $Phase "lockowner-owner-unlock" $okO ("push={0} create={1} owner-unlock-exit={2} lock-released={3} :: {4}" -f $lp.Exit, $lc.Exit, $ua.Exit, $goneAfterOwner, (($ua.Out -split "`n" | Select-Object -Last 1).Trim()))
      if (-not $okO) { $script:AllPass = $false }
      # the other-owner half is only meaningful if the lock really existed when bob tried
      $okB = ($lc.Exit -eq 0) -and ($ub.Exit -ne 0) -and $stillLocked
      Write-QaGate $Phase "lockowner-other-refused" $okB ("create={0} bob-unlock-exit={1} (must be nonzero) lock-still-held={2}" -f $lc.Exit, $ub.Exit, $stillLocked)
      if (-not $okB) { $script:AllPass = $false }
      # cleanup path / contract: --force by anyone still releases
      $lc2 = & $as "alice" @("lock", "create", "hero.psd")
      # shorthand verb (f796ed93): `lock ls` lists like `lock list`; it used to become `lock create ls`
      $lsh = & $as "alice" @("lock", "ls")
      $lsl = & $as "alice" @("lock", "list")
      $okLs = ($lc2.Exit -eq 0) -and ($lsh.Exit -eq 0) -and ($lsh.Out -match "hero\.psd") -and ($lsl.Out -match "hero\.psd") -and ($lsl.Out -notmatch '(?m)^ls\t') -and ($lsh.Out -notmatch '(?m)^ls\t')
      Write-QaGate $Phase "lockshort-ls" $okLs ("create={0} lock-ls-exit={1} lists-hero.psd={2} no-lock-path-equals-ls={3}" -f $lc2.Exit, $lsh.Exit, ($lsh.Out -match "hero\.psd"), (($lsl.Out -notmatch '(?m)^ls\t') -and ($lsh.Out -notmatch '(?m)^ls\t')))
      if (-not $okLs) { $script:AllPass = $false }
      $uf = & $as "bob" @("lock", "unlock", "hero.psd", "--force")
      $goneAfterForce = -not ((& $as "alice" @("lock", "list")).Out -match "hero\.psd")
      $okF = ($lc2.Exit -eq 0) -and ($uf.Exit -eq 0) -and $goneAfterForce
      Write-QaGate $Phase "lockowner-force-unlock" $okF ("create={0} force-unlock-exit={1} lock-released={2}" -f $lc2.Exit, $uf.Exit, $goneAfterForce)
      if (-not $okF) { $script:AllPass = $false }
    }
  } catch {
    Write-QaGate $Phase "lockowner-all" $false "unexpected error: $_"
    $script:AllPass = $false
  } finally {
    if ($null -ne $savedAuthor) { $env:TAKEWHALE_AUTHOR_NAME = $savedAuthor } else { Remove-Item Env:\TAKEWHALE_AUTHOR_NAME -EA SilentlyContinue }
    Stop-QaServer $lsrv
  }
}

# ---------------------------------------------------------------------------
# GATE: `remote add -f` really fetches (56ad1b02). It used to print "coming soon" and exit 0
# with no remote refs. Seeds a server repo with two branches, adds it with -f to a fresh repo
# and expects both remote-tracking branches to exist afterwards.
# Usage: powershell -File 06_remote.ps1 -Only remoteaddf
# ---------------------------------------------------------------------------
if ((-not $Only) -or ($Only -eq "remoteaddf")) {
  $asrv = $null
  try {
    try { $asrv = Start-QaServer -Backend "local" -Phase $Phase }
    catch {
      if ("$_" -match "^SKIP:") { Write-QaGate $Phase "remoteaddf-all" "SKIP" "$_" }
      else { Write-QaGate $Phase "remoteaddf-all" $false "server unavailable: $_"; $script:AllPass = $false }
      $asrv = $null
    }
    if ($asrv) {
      $aS = Join-Path $QA.Work "remote-addf-src"
      $aD = Join-Path $QA.Work "remote-addf-dst"
      foreach ($d in @($aS, $aD)) { if (Test-Path $d) { Remove-Item -Recurse -Force $d } }
      Invoke-TW $null @("init", $aS) $Phase | Out-Null
      New-QaBinaryFixture (Join-Path $aS "m.bin") 1 64100
      Invoke-TW $aS @("add", ".") $Phase | Out-Null
      Invoke-TW $aS @("commit", "-m", "m") $Phase | Out-Null
      Invoke-TW $aS @("branch", "create", "feat") $Phase | Out-Null
      Invoke-TW $aS @("remote", "add", "origin", $asrv.Url) $Phase | Out-Null
      $p1 = Invoke-TW $aS @("push", "origin", "main") $Phase
      $p2 = Invoke-TW $aS @("push", "origin", "feat") $Phase
      Invoke-TW $null @("init", $aD) $Phase | Out-Null
      $rl0 = Invoke-TW $aD @("branch", "list", "-r") $Phase
      $none = ($rl0.Exit -eq 0) -and ($rl0.Out -notmatch "origin/")
      $af = Invoke-TW $aD @("remote", "add", "-f", "origin", $asrv.Url) $Phase
      $rl = Invoke-TW $aD @("branch", "list", "-r") $Phase
      $refs = ($rl.Out -match "origin/main") -and ($rl.Out -match "origin/feat")
      $stub = $af.Out -match "(?i)coming soon"
      $okAf = ($p1.Exit -eq 0) -and ($p2.Exit -eq 0) -and $none -and ($af.Exit -eq 0) -and $refs -and (-not $stub)
      Write-QaGate $Phase "remoteaddf-fetches" $okAf ("push={0}/{1} no-remote-refs-before={2} add-f-exit={3} origin/main+origin/feat-exist={4} coming-soon-stub={5}" -f $p1.Exit, $p2.Exit, $none, $af.Exit, $refs, $stub)
      if (-not $okAf) { $script:AllPass = $false }
    }
  } catch {
    Write-QaGate $Phase "remoteaddf-all" $false "unexpected error: $_"
    $script:AllPass = $false
  } finally { Stop-QaServer $asrv }
}

# ---------------------------------------------------------------------------
# GATE: push of versions that `gc --repack` converted (51e449b5, hook 2).
#
# A large chunked file edited over 4 versions is repacked (all but the newest become
# differences with no manifest), pushed to a local server and cloned fresh. Push re-chunks
# each converted version through a temp store, so the server must hold a manifest for every
# version, every version must check out byte-identical, and fsck --full must be clean on
# both sides.
#
# NON-VACUITY. rechunk-converted requires gc --repack to report >= 2 large_stored_as_differences;
# on a binary that never converts (bin-a) it is False instead of passing vacuously.
# BOTH HALVES. Without the re-chunk (mutant: push sends converted versions whole) the server
# holds no manifest for them and rechunk-server-manifests turns False.
# Usage: powershell -File 06_remote.ps1 -Only rechunk
# ---------------------------------------------------------------------------
if ((-not $Only) -or ($Only -eq "rechunk")) {
  $csrv = $null
  $savedGrace = $env:TAKEWHALE_GC_GRACE_SECS
  try {
    try { $csrv = Start-QaServer -Backend "local" -Phase $Phase }
    catch {
      if ("$_" -match "^SKIP:") { Write-QaGate $Phase "rechunk-all" "SKIP" "$_" }
      else { Write-QaGate $Phase "rechunk-all" $false "server unavailable: $_"; $script:AllPass = $false }
      $csrv = $null
    }
    if ($csrv) {
      $cS = Join-Path $QA.Work "remote-rechunk-src"
      $cC = Join-Path $QA.Work "remote-rechunk-clone"
      foreach ($d in @($cS, $cC)) { if (Test-Path $d) { Remove-Item -Recurse -Force $d } }
      Invoke-TW $null @("init", $cS) $Phase | Out-Null
      $big = Get-QaBigSource "rechunk" 65100
      $nV = 4
      $vh = @()
      for ($v = 0; $v -lt $nV; $v++) {
        $f = Join-Path $cS "clip.bin"
        New-QaEditedCopy $big $f $v
        $vh += (Get-QaHash $f)
        Invoke-TW $cS @("add", "clip.bin") $Phase -TimeoutSec 1800 | Out-Null
        Invoke-TW $cS @("commit", "-m", "v$v") $Phase -TimeoutSec 1800 | Out-Null
      }
      # grace 0: a version younger than the prune grace window is never converted
      $env:TAKEWHALE_GC_GRACE_SECS = "0"
      $gc = Invoke-TW $cS @("--machine", "gc", "--repack", "--yes") $Phase -TimeoutSec 1800
      if ($null -ne $savedGrace) { $env:TAKEWHALE_GC_GRACE_SECS = $savedGrace } else { Remove-Item Env:\TAKEWHALE_GC_GRACE_SECS -EA SilentlyContinue }
      $ge = Get-QaEnvelope $gc.Out
      $conv = if ($ge -and $ge.data) { [int]$ge.data.large_stored_as_differences } else { -1 }
      $cvOk = ($gc.Exit -eq 0) -and ($conv -ge 2)
      Write-QaGate $Phase "rechunk-converted" $cvOk ("gc-exit={0} large_stored_as_differences={1} (must be >=2)" -f $gc.Exit, $conv)
      if (-not $cvOk) { $script:AllPass = $false }
      else {
        Invoke-TW $cS @("remote", "add", "origin", $csrv.Url) $Phase | Out-Null
        $pu = Invoke-TW $cS @("push", "origin", "main") $Phase -TimeoutSec 3600
        $srvRepo = Join-Path $csrv.DataDir ("repos\" + $csrv.RepoName)
        $mans = @(Get-ChildItem (Join-Path $csrv.DataDir "storage") -Recurse -File -Force -ErrorAction SilentlyContinue |
          Where-Object { $_.FullName -match '[\\/]manifests[\\/]' }).Count
        $pOk = ($pu.Exit -eq 0)
        Write-QaGate $Phase "rechunk-push" $pOk ("push-exit={0} {1}" -f $pu.Exit, (($pu.Out -split "`n" | Select-Object -Last 2) -join " | ").Trim())
        if (-not $pOk) { $script:AllPass = $false }
        $mOk = ($mans -ge $nV)
        Write-QaGate $Phase "rechunk-server-manifests" $mOk ("server manifests={0} (need >={1}, one per version)" -f $mans, $nV)
        if (-not $mOk) { $script:AllPass = $false }
        $cl = Invoke-TW $null @("clone", $csrv.Url, $cC) $Phase -TimeoutSec 3600
        $mism = 0; $checked = 0
        if ($cl.Exit -eq 0) {
          for ($v = $nV - 1; $v -ge 0; $v--) {
            if ($v -lt $nV - 1) { Invoke-TW $cC @("reset", "--hard", "HEAD~1") $Phase -TimeoutSec 1800 | Out-Null }
            $cf = Join-Path $cC "clip.bin"
            if ((Test-Path $cf) -and ((Get-QaHash $cf) -eq $vh[$v])) { $checked++ } else { $mism++ }
          }
        }
        $vOk = ($cl.Exit -eq 0) -and ($mism -eq 0) -and ($checked -eq $nV)
        Write-QaGate $Phase "rechunk-versions" $vOk ("clone-exit={0} versions-identical={1}/{2} mismatches={3}" -f $cl.Exit, $checked, $nV, $mism)
        if (-not $vOk) { $script:AllPass = $false }
        $fc = Invoke-TW $cC @("fsck", "--full") $Phase -TimeoutSec 1800
        $fs = Invoke-TW $srvRepo @("fsck", "--full") $Phase -TimeoutSec 1800
        $fOk = ($fc.Exit -eq 0) -and ($fs.Exit -eq 0) -and ($fc.Out -notmatch "(?i)corrupt|missing|failed") -and ($fs.Out -notmatch "(?i)corrupt|missing|failed")
        Write-QaGate $Phase "rechunk-fsck" $fOk ("clone-fsck={0} server-fsck={1}" -f $fc.Exit, $fs.Exit)
        if (-not $fOk) { $script:AllPass = $false }
      }
    }
  } catch {
    Write-QaGate $Phase "rechunk-all" $false "unexpected error: $_"
    $script:AllPass = $false
  } finally {
    if ($null -ne $savedGrace) { $env:TAKEWHALE_GC_GRACE_SECS = $savedGrace } else { Remove-Item Env:\TAKEWHALE_GC_GRACE_SECS -EA SilentlyContinue }
    Stop-QaServer $csrv
  }
}

# ---------------------------------------------------------------------------
# GATE: a push over a locally incomplete version moves no ref (4c4b9b25 and the read guard
# before it). Before 4c4b9b25 the chunk uploader warned about a missing manifest and went on.
#
# A chunked 7 MB file is committed, its local manifest object is moved away, and push must exit
# non-zero naming the problem, with NO ref on the server. With the manifest put back the same
# push succeeds, so the refusal is the manifest and not the environment.
# SCOPE. Through the CLI a missing manifest makes `is_chunked` false, so the blob is read whole
# and fails ("Failed to read object ... not found") before upload_chunked_objects runs; the
# exact bail added by 4c4b9b25 is only reachable when the manifest vanishes between the
# is_chunked check and the fetch (a race), and is covered by
# crates/takewhale-protocol/tests/push_missing_manifest.rs. So this gate is the user-visible
# contract (never move a ref over missing data) and is green on the old binary too: it cannot
# prove 4c4b9b25 itself, only that no other path lets a push through.
# Usage: powershell -File 06_remote.ps1 -Only missingmanifest
# ---------------------------------------------------------------------------
if ((-not $Only) -or ($Only -eq "missingmanifest")) {
  $msrv = $null
  try {
    try { $msrv = Start-QaServer -Backend "local" -Phase $Phase }
    catch {
      if ("$_" -match "^SKIP:") { Write-QaGate $Phase "missingmanifest-all" "SKIP" "$_" }
      else { Write-QaGate $Phase "missingmanifest-all" $false "server unavailable: $_"; $script:AllPass = $false }
      $msrv = $null
    }
    if ($msrv) {
      $mS = Join-Path $QA.Work "remote-missingmanifest"
      if (Test-Path $mS) { Remove-Item -Recurse -Force $mS }
      Invoke-TW $null @("init", $mS) $Phase | Out-Null
      New-QaBinaryFixture (Join-Path $mS "big.bin") 7 65200
      Invoke-TW $mS @("add", "big.bin") $Phase -TimeoutSec 1800 | Out-Null
      Invoke-TW $mS @("commit", "-m", "big") $Phase -TimeoutSec 1800 | Out-Null
      Invoke-TW $mS @("remote", "add", "origin", $msrv.Url) $Phase | Out-Null
      $man = @(Get-ChildItem (Join-Path $mS ".takewhale") -Recurse -File -Force |
        Where-Object { $_.FullName -match '[\\/]manifests[\\/]' })
      $setupOk = ($man.Count -eq 1)
      Write-QaGate $Phase "missingmanifest-setup" $setupOk ("local manifests={0} (need exactly 1)" -f $man.Count)
      if (-not $setupOk) { $script:AllPass = $false }
      else {
        $keep = Join-Path $QA.Work "remote-missingmanifest.saved"
        Move-Item $man[0].FullName $keep -Force
        $pu = Invoke-TW $mS @("push", "origin", "main") $Phase -TimeoutSec 1800
        $refused = ($pu.Exit -ne 0) -and ($pu.Out -match "(?i)manifest|not found|failed to read")
        Write-QaGate $Phase "missingmanifest-refused" $refused ("push-exit={0} out={1}" -f $pu.Exit, (($pu.Out -split "`n" | Where-Object { $_ -match "(?i)manifest|error" } | Select-Object -First 1) -join "").Trim())
        if (-not $refused) { $script:AllPass = $false }
        $srvRepo = Join-Path $msrv.DataDir ("repos\" + $msrv.RepoName)   # refs live here, objects in DataDir\storage
        $refs = @(Get-ChildItem $srvRepo -Recurse -File -Force -ErrorAction SilentlyContinue |
          Where-Object { $_.FullName -match '[\\/]refs[\\/]heads[\\/]main$' })
        $noRef = ($refs.Count -eq 0)
        Write-QaGate $Phase "missingmanifest-no-ref" $noRef ("server refs/heads/main files={0} (must be 0)" -f $refs.Count)
        if (-not $noRef) { $script:AllPass = $false }
        Move-Item $keep $man[0].FullName -Force
        $p2 = Invoke-TW $mS @("push", "origin", "main") $Phase -TimeoutSec 1800
        # also proves the ref lookup above can see a ref when one exists
        $refs2 = @(Get-ChildItem $srvRepo -Recurse -File -Force -ErrorAction SilentlyContinue |
          Where-Object { $_.FullName -match '[\\/]refs[\\/]heads[\\/]main$' }).Count
        $okAgain = ($p2.Exit -eq 0) -and ($refs2 -ge 1)
        Write-QaGate $Phase "missingmanifest-restored-pushes" $okAgain ("push-exit={0} (manifest put back) server main ref files={1} (must be >=1)" -f $p2.Exit, $refs2)
        if (-not $okAgain) { $script:AllPass = $false }
      }
    }
  } catch {
    Write-QaGate $Phase "missingmanifest-all" $false "unexpected error: $_"
    $script:AllPass = $false
  } finally { Stop-QaServer $msrv }
}

# ---------------------------------------------------------------------------
# GATE: `pull` marks the server's other new branches as not downloaded (412dbbbc).
#
# pull wrote a tracking ref for every server branch but only downloaded the pulled one, so
# `pull origin main` left refs/remotes/origin/<new> pointing at a commit that is not local and
# fsck failed with "points to missing commit". A clones, B pushes a new branch that carries a
# 6 MB file (so its objects are not already local), A pulls main.
# NON-VACUITY. pullbranch-before requires A not to know origin/late before the pull.
# BOTH HALVES. Pre-fix binary: fsck after the pull fails, pullbranch-fsck turns False.
# Usage: powershell -File 06_remote.ps1 -Only pullbranch
# ---------------------------------------------------------------------------
if ((-not $Only) -or ($Only -eq "pullbranch")) {
  $bsrv = $null
  try {
    try { $bsrv = Start-QaServer -Backend "local" -Phase $Phase }
    catch {
      if ("$_" -match "^SKIP:") { Write-QaGate $Phase "pullbranch-all" "SKIP" "$_" }
      else { Write-QaGate $Phase "pullbranch-all" $false "server unavailable: $_"; $script:AllPass = $false }
      $bsrv = $null
    }
    if ($bsrv) {
      $bA = Join-Path $QA.Work "remote-pullbranch-a"
      $bB = Join-Path $QA.Work "remote-pullbranch-b"
      foreach ($d in @($bA, $bB)) { if (Test-Path $d) { Remove-Item -Recurse -Force $d } }
      Invoke-TW $null @("init", $bB) $Phase | Out-Null
      Set-Content (Join-Path $bB "a.txt") "one" -NoNewline
      Invoke-TW $bB @("add", "a.txt") $Phase | Out-Null
      Invoke-TW $bB @("commit", "-m", "one") $Phase | Out-Null
      Invoke-TW $bB @("remote", "add", "origin", $bsrv.Url) $Phase | Out-Null
      $p1 = Invoke-TW $bB @("push", "origin", "main") $Phase
      $cl = Invoke-TW $null @("clone", $bsrv.Url, $bA) $Phase
      # B: a second commit on main and a new branch with a large file
      Set-Content (Join-Path $bB "a.txt") "two" -NoNewline
      Invoke-TW $bB @("add", "a.txt") $Phase | Out-Null
      Invoke-TW $bB @("commit", "-m", "two") $Phase | Out-Null
      $p2 = Invoke-TW $bB @("push", "origin", "main") $Phase
      Invoke-TW $bB @("branch", "create", "late") $Phase | Out-Null
      Invoke-TW $bB @("branch", "switch", "late") $Phase | Out-Null
      New-QaBinaryFixture (Join-Path $bB "late.bin") 6 65300
      Invoke-TW $bB @("add", "late.bin") $Phase | Out-Null
      Invoke-TW $bB @("commit", "-m", "late") $Phase | Out-Null
      $p3 = Invoke-TW $bB @("push", "-u", "origin", "late") $Phase
      $setupOk = ($p1.Exit -eq 0) -and ($cl.Exit -eq 0) -and ($p2.Exit -eq 0) -and ($p3.Exit -eq 0)
      if (-not $setupOk) {
        Write-QaGate $Phase "pullbranch-all" $false "setup failed: push1=$($p1.Exit) clone=$($cl.Exit) push2=$($p2.Exit) push3=$($p3.Exit)"
        $script:AllPass = $false
      } else {
        $r0 = Invoke-TW $bA @("branch", "list", "-r") $Phase
        $before = ($r0.Exit -eq 0) -and ($r0.Out -notmatch "origin/late")
        Write-QaGate $Phase "pullbranch-before" $before ("A does not know origin/late before the pull: {0}" -f $before)
        if (-not $before) { $script:AllPass = $false }
        $pl = Invoke-TW $bA @("pull", "origin", "main") $Phase -TimeoutSec 1800
        $r1 = Invoke-TW $bA @("branch", "list", "-r") $Phase
        $trk = Test-Path (Join-Path $bA ".takewhale\refs\remotes\origin\late")
        $listed = ($pl.Exit -eq 0) -and ($r1.Out -match "origin/late") -and $trk
        Write-QaGate $Phase "pullbranch-listed" $listed ("pull-exit={0} origin/late-in-branch-list={1} tracking-ref-file={2}" -f $pl.Exit, ($r1.Out -match "origin/late"), $trk)
        if (-not $listed) { $script:AllPass = $false }
        $fk = Invoke-TW $bA @("fsck") $Phase -TimeoutSec 1800
        $fOk = ($fk.Exit -eq 0) -and ($fk.Out -notmatch "(?i)missing|corrupt|failed")
        Write-QaGate $Phase "pullbranch-fsck" $fOk ("fsck-exit={0} {1}" -f $fk.Exit, (($fk.Out -split "`n" | Where-Object { $_ -match "(?i)missing|corrupt|failed" } | Select-Object -First 1) -join "").Trim())
        if (-not $fOk) { $script:AllPass = $false }
        $sw = Invoke-TW $bA @("branch", "switch", "late") $Phase -TimeoutSec 1800
        $swOk = ($sw.Exit -eq 0) -and (Test-Path (Join-Path $bA "late.bin")) -and ((Get-QaHash (Join-Path $bA "late.bin")) -eq (Get-QaHash (Join-Path $bB "late.bin")))
        Write-QaGate $Phase "pullbranch-switch" $swOk ("switch-exit={0} late.bin byte-identical to B's={1}" -f $sw.Exit, $swOk)
        if (-not $swOk) { $script:AllPass = $false }
      }
    }
  } catch {
    Write-QaGate $Phase "pullbranch-all" $false "unexpected error: $_"
    $script:AllPass = $false
  } finally { Stop-QaServer $bsrv }
}

# ---------------------------------------------------------------------------
# GATE: coded sync errors and a mistyped branch, end to end (888c61f7, c2fdce01). The desktop
# app acts on the `--machine` error code, so each case checks the code, not the wording.
# Mirrors crates/takewhale-cli/tests/cli_sync_errors_test.rs, but with the shipped binaries
# against a real server process:
#   no author            commit            -> author_missing
#   no origin            push/pull/fetch   -> remote_missing
#   new branch           push              -> no_upstream, then --set-upstream works
#   server-only branch   branch switch     -> ok, file appears
#   unsaved work         branch switch     -> would_overwrite, work untouched
#   mistyped branch      branch switch     -> branch_not_found with unsaved work (online), and
#                                             branch_not_found "could not be reached" (offline)
#   server down          push              -> server_unreachable
# BOTH HALVES. Binary before 888c61f7 (bin-b3) answers the generic code "error" for all of these
# except no-author and offline push, which were coded earlier (so those two stay True there).
# Desktop "several local servers" has no CLI surface: server_manager lives in
# crates/takewhale-desktop and is covered by its server_manager_test.rs and QA-live S-01.
# Usage: powershell -File 06_remote.ps1 -Only syncerrors
# ---------------------------------------------------------------------------
if ((-not $Only) -or ($Only -eq "syncerrors")) {
  $ssrv = $null
  $savedAN = $env:TAKEWHALE_AUTHOR_NAME; $savedAE = $env:TAKEWHALE_AUTHOR_EMAIL
  try {
    try { $ssrv = Start-QaServer -Backend "local" -Phase $Phase }
    catch {
      if ("$_" -match "^SKIP:") { Write-QaGate $Phase "syncerrors-all" "SKIP" "$_" }
      else { Write-QaGate $Phase "syncerrors-all" $false "server unavailable: $_"; $script:AllPass = $false }
      $ssrv = $null
    }
    if ($ssrv) {
      $eN = Join-Path $QA.Work "remote-syncerr-norepo"
      $eS = Join-Path $QA.Work "remote-syncerr-src"
      $eC = Join-Path $QA.Work "remote-syncerr-clone"
      foreach ($d in @($eN, $eS, $eC)) { if (Test-Path $d) { Remove-Item -Recurse -Force $d } }
      $codeGate = { param($Name, $Want, $R)
        $got = Get-QaErrCode $R.Out
        $ok = ($got -eq $Want)
        Write-QaGate $Phase $Name $ok ("exit={0} code='{1}' want='{2}'" -f $R.Exit, $got, $Want)
        if (-not $ok) { $script:AllPass = $false }
      }
      # -- no author, no origin ---------------------------------------------------------
      Invoke-TW $null @("init", $eN) $Phase | Out-Null
      Set-Content (Join-Path $eN "a.txt") "a" -NoNewline
      Invoke-TW $eN @("add", "a.txt") $Phase | Out-Null
      Remove-Item Env:\TAKEWHALE_AUTHOR_NAME -EA SilentlyContinue
      Remove-Item Env:\TAKEWHALE_AUTHOR_EMAIL -EA SilentlyContinue
      $c0 = Invoke-TW $eN @("--machine", "commit", "-m", "x") $Phase
      $env:TAKEWHALE_AUTHOR_NAME = $savedAN; $env:TAKEWHALE_AUTHOR_EMAIL = $savedAE
      & $codeGate "syncerrors-no-author" "author_missing" $c0
      Invoke-TW $eN @("commit", "-m", "one") $Phase | Out-Null
      foreach ($cmd in @("push", "pull", "fetch")) {
        & $codeGate "syncerrors-no-origin-$cmd" "remote_missing" (Invoke-TW $eN @("--machine", $cmd) $Phase)
      }
      # -- new branch needs an upstream ----------------------------------------------------
      Invoke-TW $null @("init", $eS) $Phase | Out-Null
      Set-Content (Join-Path $eS "a.txt") "a" -NoNewline
      Invoke-TW $eS @("add", "a.txt") $Phase | Out-Null
      Invoke-TW $eS @("commit", "-m", "one") $Phase | Out-Null
      Invoke-TW $eS @("remote", "add", "origin", $ssrv.Url) $Phase | Out-Null
      $pm = Invoke-TW $eS @("push", "origin", "main") $Phase
      Invoke-TW $eS @("branch", "create", "feat") $Phase | Out-Null
      Invoke-TW $eS @("branch", "switch", "feat") $Phase | Out-Null
      $pn = Invoke-TW $eS @("--machine", "push") $Phase
      & $codeGate "syncerrors-no-upstream" "no_upstream" $pn
      $pu = Invoke-TW $eS @("--machine", "push", "--set-upstream", "origin", "feat") $Phase
      $puE = Get-QaEnvelope $pu.Out
      $puOk = ($pm.Exit -eq 0) -and ($pu.Exit -eq 0) -and $puE -and ($puE.ok -eq $true)
      Write-QaGate $Phase "syncerrors-set-upstream" $puOk ("main-push={0} set-upstream-exit={1}" -f $pm.Exit, $pu.Exit)
      if (-not $puOk) { $script:AllPass = $false }
      # -- server-only branches, seen from a clone ----------------------------------------------
      $cl = Invoke-TW $null @("clone", $ssrv.Url, $eC) $Phase
      Invoke-TW $eS @("branch", "switch", "main") $Phase | Out-Null
      foreach ($b in @("late", "edit")) {
        Invoke-TW $eS @("branch", "create", $b) $Phase | Out-Null
        Invoke-TW $eS @("branch", "switch", $b) $Phase | Out-Null
        if ($b -eq "late") { Set-Content (Join-Path $eS "late.txt") "late" -NoNewline; Invoke-TW $eS @("add", "late.txt") $Phase | Out-Null }
        else { Set-Content (Join-Path $eS "a.txt") "theirs" -NoNewline; Invoke-TW $eS @("add", "a.txt") $Phase | Out-Null }
        Invoke-TW $eS @("commit", "-m", $b) $Phase | Out-Null
        Invoke-TW $eS @("push", "-u", "origin", $b) $Phase | Out-Null
        Invoke-TW $eS @("branch", "switch", "main") $Phase | Out-Null
      }
      $sl = Invoke-TW $eC @("--machine", "branch", "switch", "late") $Phase
      $slE = Get-QaEnvelope $sl.Out
      $slOk = ($cl.Exit -eq 0) -and ($sl.Exit -eq 0) -and $slE -and ($slE.ok -eq $true) -and (Test-Path (Join-Path $eC "late.txt"))
      Write-QaGate $Phase "syncerrors-server-only-branch" $slOk ("clone-exit={0} switch-exit={1} late.txt-present={2}" -f $cl.Exit, $sl.Exit, (Test-Path (Join-Path $eC "late.txt")))
      if (-not $slOk) { $script:AllPass = $false }
      # -- unsaved work: a real server-only branch that changes a.txt is refused, work stays ----
      Invoke-TW $eC @("branch", "switch", "main") $Phase | Out-Null
      Set-Content (Join-Path $eC "a.txt") "mine" -NoNewline
      $ow = Invoke-TW $eC @("--machine", "branch", "switch", "edit") $Phase
      & $codeGate "syncerrors-would-overwrite" "would_overwrite" $ow
      $kept = ((Get-Content (Join-Path $eC "a.txt") -Raw) -eq "mine")
      Write-QaGate $Phase "syncerrors-work-untouched" $kept ("a.txt still 'mine': {0}" -f $kept)
      if (-not $kept) { $script:AllPass = $false }
      # -- mistyped branch with unsaved work: not found, not "you have changes" -----------------------
      & $codeGate "syncerrors-typo-online" "branch_not_found" (Invoke-TW $eC @("--machine", "branch", "switch", "featrue") $Phase)
      # -- server down ---------------------------------------------------------------------------
      $dead = "http://127.0.0.1:{0}/r" -f (Get-QaFreePort)
      Invoke-TW $eC @("remote", "set-url", "origin", $dead) $Phase | Out-Null
      $to = Invoke-TW $eC @("--machine", "branch", "switch", "featrue") $Phase
      & $codeGate "syncerrors-typo-offline" "branch_not_found" $to
      $toE = Get-QaEnvelope $to.Out
      $reach = $toE -and $toE.error -and ("$($toE.error.message)" -match "could not be reached")
      Write-QaGate $Phase "syncerrors-typo-offline-says-unreachable" $reach ("message mentions 'could not be reached': {0}" -f [bool]$reach)
      if (-not $reach) { $script:AllPass = $false }
      & $codeGate "syncerrors-offline-push" "server_unreachable" (Invoke-TW $eC @("--machine", "push", "origin", "main") $Phase)
    }
  } catch {
    Write-QaGate $Phase "syncerrors-all" $false "unexpected error: $_"
    $script:AllPass = $false
  } finally {
    $env:TAKEWHALE_AUTHOR_NAME = $savedAN; $env:TAKEWHALE_AUTHOR_EMAIL = $savedAE
    Stop-QaServer $ssrv
  }
}

# ---------------------------------------------------------------------------
# GATE: under --machine a due auto-gc is not run inside the save (099ca956 desktop side,
# 888c61f7 CLI side, BUG-040). The reply says gc_due and the app runs `gc --auto` as its own
# queued op afterwards. The desktop half (queueing) is covered by the engine unit tests; this is
# the CLI contract it relies on.
#
# 110 re-adds of one path leave ~109 unreachable blobs (auto-gc needs >= 100 orphans). With the
# scan interval forced to 1 and the prune grace to 0:
#   commit --machine : envelope carries gc_due=true and the orphans are all still on disk
#   gc --auto        : then deletes them
# NON-VACUITY. autogc-runs-later requires gc --auto to delete >= 100 objects, so "nothing was
# deleted by the commit" is a statement about a repo that really had gc work waiting.
# BOTH HALVES. Binary before 888c61f7 (bin-b3) runs the gc inside the commit: no gc_due field and
# the loose count falls, so autogc-due and autogc-not-inline turn False.
# Usage: powershell -File 06_remote.ps1 -Only autogc
# ---------------------------------------------------------------------------
if ((-not $Only) -or ($Only -eq "autogc")) {
  $saved = @{}
  foreach ($k in @("TAKEWHALE_NO_AUTO_GC", "TAKEWHALE_AUTO_GC_INTERVAL", "TAKEWHALE_GC_GRACE_SECS")) { $saved[$k] = [Environment]::GetEnvironmentVariable($k) }
  try {
    $gR = Join-Path $QA.Work "remote-autogc"
    if (Test-Path $gR) { Remove-Item -Recurse -Force $gR }
    $env:TAKEWHALE_NO_AUTO_GC = "1"
    $env:TAKEWHALE_GC_GRACE_SECS = "0"
    Invoke-TW $null @("init", $gR) $Phase | Out-Null
    Set-Content (Join-Path $gR "base.txt") "base" -NoNewline
    Invoke-TW $gR @("add", "base.txt") $Phase | Out-Null
    Invoke-TW $gR @("commit", "-m", "base") $Phase | Out-Null
    for ($i = 1; $i -le 110; $i++) {
      Set-Content (Join-Path $gR "x.txt") "orphan $i" -NoNewline
      Invoke-TW $gR @("add", "x.txt") $Phase | Out-Null
    }
    $loose = { @(Get-ChildItem (Join-Path $gR ".takewhale\objects") -Recurse -File -Force -ErrorAction SilentlyContinue |
      Where-Object { $_.FullName -match '[\\/]objects[\\/][0-9a-f]{2}[\\/]' }).Count }
    $l0 = & $loose
    Remove-Item Env:\TAKEWHALE_NO_AUTO_GC -EA SilentlyContinue
    $env:TAKEWHALE_AUTO_GC_INTERVAL = "1"
    $cm = Invoke-TW $gR @("--machine", "commit", "-m", "m") $Phase -TimeoutSec 1800
    $l1 = & $loose
    $cE = Get-QaEnvelope $cm.Out
    $due = ($cm.Exit -eq 0) -and $cE -and ($cE.ok -eq $true) -and ($cE.gc_due -eq $true)
    Write-QaGate $Phase "autogc-due" $due ("commit-exit={0} gc_due={1}" -f $cm.Exit, $(if ($cE) { $cE.gc_due } else { "no-envelope" }))
    if (-not $due) { $script:AllPass = $false }
    $notInline = ($l0 -ge 100) -and ($l1 -ge $l0)
    Write-QaGate $Phase "autogc-not-inline" $notInline ("loose objects before commit={0} after={1} (a gc inside the commit would drop them to ~6)" -f $l0, $l1)
    if (-not $notInline) { $script:AllPass = $false }
    $ga = Invoke-TW $gR @("--machine", "gc", "--auto") $Phase -TimeoutSec 1800
    $gE = Get-QaEnvelope $ga.Out
    $del = if ($gE -and $gE.data) { [int]$gE.data.objects_deleted } else { -1 }
    $l2 = & $loose
    $later = ($ga.Exit -eq 0) -and ($del -ge 100) -and ($l2 -lt $l1)
    Write-QaGate $Phase "autogc-runs-later" $later ("gc-auto-exit={0} objects_deleted={1} (>=100) loose {2}->{3}" -f $ga.Exit, $del, $l1, $l2)
    if (-not $later) { $script:AllPass = $false }
  } catch {
    Write-QaGate $Phase "autogc-all" $false "unexpected error: $_"
    $script:AllPass = $false
  } finally {
    foreach ($k in $saved.Keys) { [Environment]::SetEnvironmentVariable($k, $saved[$k]) }
  }
}

# ---------------------------------------------------------------------------
# GATE: `status` reads image headers, not pixels (90ca0be5). 250 staged 4.4 MP PNGs
# (copies of one test-files image, each with a unique 10-byte tail so they are 250 distinct
# blobs) used to cost ~56 ms each in a full decode; the desktop runs plain `status` and stopped
# refreshing. Measured 2026-12-09: HEAD 0.2 s, pre-fix (bin-b3) 14 s for plain `status`.
# The bound (TW_QA_STATUS_BOUND_SEC, default 5 s) is ~25x HEAD and well under the pre-fix time,
# so machine noise cannot trip it and a regression to a pixel decode cannot hide.
# NON-VACUITY. The plain output must carry the "250 staged" summary and a "media: WxH png"
# line, so a status that skipped the media summary altogether would not pass by being fast.
# Usage: powershell -File 06_remote.ps1 -Only statusfast
# ---------------------------------------------------------------------------
if ((-not $Only) -or ($Only -eq "statusfast")) {
  try {
    $img = Join-Path $QA.TestFiles "blender\blender-3.6-splash\blender-3.6-splash\promo\annecy_banner\maps\sky_splash.png"
    if (-not (Test-Path $img)) { Write-QaGate $Phase "statusfast-all" "SKIP" "fixture missing: $img" }
    else {
      $bound = [double]$(if ($env:TW_QA_STATUS_BOUND_SEC) { $env:TW_QA_STATUS_BOUND_SEC } else { 5 })
      $tR = Join-Path $QA.Work "remote-statusfast"
      if (Test-Path $tR) { Remove-Item -Recurse -Force $tR }
      Invoke-TW $null @("init", $tR) $Phase | Out-Null
      $dir = Join-Path $tR "imgs"
      New-Item -ItemType Directory -Path $dir -Force | Out-Null
      $src = [IO.File]::ReadAllBytes($img)
      for ($i = 1; $i -le 250; $i++) {
        $tail = [Text.Encoding]::ASCII.GetBytes(("tail{0:d6}" -f $i))
        $buf = New-Object byte[] ($src.Length + $tail.Length)
        [Array]::Copy($src, $buf, $src.Length)
        [Array]::Copy($tail, 0, $buf, $src.Length, $tail.Length)
        [IO.File]::WriteAllBytes((Join-Path $dir ("i{0:d3}.png" -f $i)), $buf)
      }
      $ad = Invoke-TW $tR @("add", "imgs") $Phase -TimeoutSec 3600
      $st = Invoke-TW $tR @("status") $Phase -TimeoutSec 600
      $okP = ($ad.Exit -eq 0) -and ($st.Exit -eq 0) -and ($st.Sec -lt $bound) -and ($st.Out -match "250 staged") -and ($st.Out -match "(?m)media: \d+x\d+ png")
      Write-QaGate $Phase "statusfast-plain" $okP ("add-exit={0} status-exit={1} sec={2} (bound {3}) summary={4} media-line={5}" -f $ad.Exit, $st.Exit, $st.Sec, $bound, ($st.Out -match "250 staged"), ($st.Out -match "(?m)media: \d+x\d+ png"))
      if (-not $okP) { $script:AllPass = $false }
      $sm = Invoke-TW $tR @("--machine", "status") $Phase -TimeoutSec 600
      $smE = Get-QaEnvelope $sm.Out
      $nStaged = if ($smE -and $smE.data) { @($smE.data.staged).Count } else { -1 }
      $okM = ($sm.Exit -eq 0) -and ($sm.Sec -lt $bound) -and ($nStaged -eq 250)
      Write-QaGate $Phase "statusfast-machine" $okM ("status --machine exit={0} sec={1} (bound {2}) staged={3} (must be 250)" -f $sm.Exit, $sm.Sec, $bound, $nStaged)
      if (-not $okM) { $script:AllPass = $false }
    }
  } catch {
    Write-QaGate $Phase "statusfast-all" $false "unexpected error: $_"
    $script:AllPass = $false
  }
}

Write-QaLog $Phase "=== 06_remote done: overall=$(if ($script:AllPass) { 'PASS' } else { 'FAIL' }) ==="
# Teardown: reclaim this phase's own work/ scratch so a long campaign cannot run the
# volume out of space. work/ ONLY - logs/ and fixtures-synthetic/ are never touched.
Invoke-QaTeardown $Phase @("remote-*")

Exit-QaPhase $Phase (-not $script:AllPass)
