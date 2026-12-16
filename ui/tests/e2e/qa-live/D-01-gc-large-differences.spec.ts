import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, utimesSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { randomBytes } from 'node:crypto'
import { test } from '@playwright/test'
import { WORK } from './env'
import { Recorder, workDir } from './rec'
import { startServer } from './server'

// D-01: `gc --repack` stores old versions of a large (chunked) file as differences from the
// next newer one. CLI only. The words checked here are the ones MaintenanceView shows; the
// mocked spec and a Rust test pin the GUI side to the same text.

const out = (r: { stdout: string; stderr: string }) => `${r.stdout}\n${r.stderr}`.trim()
const data = (stdout: string): Record<string, unknown> => {
  try { return (JSON.parse(stdout) as { data: Record<string, unknown> }).data } catch { return {} }
}
/** Files in `<repo>/.takewhale/objects/<store>/<sub>`. */
const count = (repo: string, sub: string) => {
  const root = join(repo, '.takewhale', 'objects')
  const store = readdirSync(root, { withFileTypes: true }).find((e) => e.isDirectory() && !e.name.startsWith('.')) // not .staging
  try { return store ? readdirSync(join(root, store.name, sub)).length : -1 } catch { return 0 }
}

/** Files at any depth under `dir` whose path has a `manifests` folder. */
const manifestsUnder = (dir: string): number =>
  !existsSync(dir) ? 0 : readdirSync(dir, { withFileTypes: true }).reduce((n, e) => {
    const p = join(dir, e.name)
    return n + (e.isDirectory() ? manifestsUnder(p) : /[\\/]manifests[\\/]/.test(p) ? 1 : 0)
  }, 0)

/** Make every file under `dir` two hours old, so the 1 h grace period has passed. */
const age = (dir: string) => {
  const t = new Date(Date.now() - 2 * 3600_000)
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name)
    if (e.isDirectory()) age(p)
    else utimesSync(p, t, t)
  }
}

test('D-01 gc --repack: large files stored as differences, freed after grace, read back', async () => {
  const rec = await Recorder.start('D-01', 'gc-large-differences')
  const repo = workDir('D-01')
  rmSync(repo, { recursive: true, force: true })
  mkdirSync(repo, { recursive: true })
  const sh = (args: string[], env?: Record<string, string>) => rec.cli(repo, args, { quietFrame: true, env })

  // Three 6 MiB versions that share one body: each differs by a small edit.
  const body = randomBytes(6 * 1024 * 1024)
  const versions = [0, 1, 2].map((i) => {
    const v = Buffer.from(body)
    v.fill(i + 1, i * 1000, i * 1000 + 64)
    return v
  })
  await sh(['init'])
  for (const [i, v] of versions.entries()) {
    writeFileSync(join(repo, 'clip.bin'), v)
    await sh(['add', 'clip.bin'])
    await sh(['commit', '-m', `v${i + 1}`])
  }
  const manifests = count(repo, 'manifests')
  rec.check(manifests >= 3, 'the file is chunked: one manifest per version', `manifests ${manifests}`)

  // A preview changes nothing.
  const prev = data((await sh(['--machine', 'gc', '--repack', '--dry-run'])).stdout)
  rec.check(prev.dry_run === true && prev.large_stored_as_differences === 0 && count(repo, 'manifests') === manifests, 'a preview converts nothing and removes no manifest', JSON.stringify(prev).slice(0, 200))

  // A real run, default grace period: converted, nothing freed yet.
  const run = await sh(['--machine', 'gc', '--repack', '--yes'])
  const d = data(run.stdout)
  rec.check(run.code === 0 && d.large_stored_as_differences === 2, '2 large files stored as differences', JSON.stringify(d).slice(0, 300))
  rec.check(d.large_bytes_freed === 0 && d.chunk_sweep_skipped === false, 'nothing freed inside the grace period, sweep not skipped', `freed ${String(d.large_bytes_freed)}`)
  const human = await sh(['gc', '--repack', '--yes'])
  rec.check(human.code === 0 && !/Large files stored as differences/.test(out(human)), 'a second run has nothing new to convert', out(human).slice(-160))

  // Past the grace period the next gc frees the chunks the conversion left loose,
  // and the figure for large files says how much.
  age(join(repo, '.takewhale', 'objects'))
  const later2 = data((await sh(['--machine', 'gc', '--repack', '--yes'])).stdout)
  rec.check(Number(later2.chunks_deleted) > 0 && Number(later2.large_bytes_freed) > 0, 'after the grace period the next gc frees the unused chunks and reports it', JSON.stringify(later2).slice(0, 300))

  // A later preview has nothing left to convert.
  const later = data((await sh(['--machine', 'gc', '--repack', '--dry-run'])).stdout)
  rec.check(later.dry_run === true && later.large_stored_as_differences === 0, 'a later preview finds nothing left to convert', JSON.stringify(later).slice(0, 200))

  const fsck = await sh(['fsck', '--full'])
  rec.check(fsck.code === 0, 'fsck is clean after the conversion and the sweep', out(fsck).slice(-160))

  // Every version reads back byte for byte (reset walks the history).
  const tip = readFileSync(join(repo, 'clip.bin')).equals(versions[2]!)
  rec.check(tip, 'version 3 (newest) is byte for byte')
  for (const i of [1, 0]) {
    const r = await sh(['reset', '--hard', 'HEAD~1'])
    const same = r.code === 0 && readFileSync(join(repo, 'clip.bin')).equals(versions[i]!)
    rec.check(same, `version ${i + 1} restores byte for byte`, `exit ${r.code}`)
  }

  // Grace 0 from the start: the same run converts and frees, and says how much.
  const repo2 = workDir('D-01b')
  rmSync(repo2, { recursive: true, force: true })
  mkdirSync(repo2, { recursive: true })
  const sh2 = (args: string[], env?: Record<string, string>) => rec.cli(repo2, args, { quietFrame: true, env })
  await sh2(['init'])
  for (const [i, v] of versions.entries()) {
    writeFileSync(join(repo2, 'clip.bin'), v)
    await sh2(['add', 'clip.bin'])
    await sh2(['commit', '-m', `v${i + 1}`])
  }
  const quick = data((await sh2(['--machine', 'gc', '--repack', '--yes'], { TAKEWHALE_GC_GRACE_SECS: '0' })).stdout)
  rec.check(quick.large_stored_as_differences === 2 && Number(quick.large_bytes_freed) > 0, 'grace 0: 2 converted and bytes freed from large files', JSON.stringify(quick).slice(0, 300))
  const fsck2 = await sh2(['fsck', '--full'])
  rec.check(fsck2.code === 0, 'fsck is clean after a conversion that freed bytes', out(fsck2).slice(-160))

  // Push that converted history to a local server (the versions stored as differences are
  // re-chunked through a temp store, 51e449b5) and read every version back from a fresh clone.
  // Done before the reset below, which moves main.
  const srvDir = join(WORK, 'D-01-srv')
  rmSync(srvDir, { recursive: true, force: true })
  const srv = await startServer(srvDir, ['d01'])
  try {
    await sh2(['remote', 'add', 'origin', srv.url('d01')])
    const push = await sh2(['push', 'origin', 'main'])
    rec.check(push.code === 0, 'the converted history pushes to a server', out(push).slice(-160))
    const served = manifestsUnder(join(srvDir, 'storage', 'd01'))
    rec.check(served >= versions.length, 'the server holds a manifest for every version (converted ones were re-chunked)', `manifests ${served}`)
    const clone = join(WORK, 'D-01-clone')
    rmSync(clone, { recursive: true, force: true })
    const cl = await rec.cli(WORK, ['clone', srv.url('d01'), clone], { quietFrame: true })
    rec.check(cl.code === 0, 'a fresh clone of the pushed history works', out(cl).slice(-160))
    const shC = (args: string[]) => rec.cli(clone, args, { quietFrame: true })
    for (const i of [2, 1, 0]) {
      if (cl.code !== 0) break
      if (i < 2) await shC(['reset', '--hard', 'HEAD~1'])
      const f = join(clone, 'clip.bin')
      rec.check(existsSync(f) && readFileSync(f).equals(versions[i]!), `clone: version ${i + 1} byte for byte`)
    }
    const fc = await shC(['fsck', '--full'])
    rec.check(fc.code === 0, 'fsck --full is clean on the clone', out(fc).slice(-160))
    const fs = await rec.cli(join(srv.dir, 'repos', 'd01'), ['fsck', '--full'], { quietFrame: true })
    rec.check(fs.code === 0, 'fsck --full is clean on the server side', out(fs).slice(-160))
  } finally {
    srv.stop()
  }
  await sh2(['reset', '--hard', 'HEAD~2'])
  rec.check(readFileSync(join(repo2, 'clip.bin')).equals(versions[0]!), 'the oldest version restores byte for byte after its chunks were freed')
  await rec.finish()
})
