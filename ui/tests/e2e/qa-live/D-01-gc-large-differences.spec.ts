import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { randomBytes } from 'node:crypto'
import { test } from '@playwright/test'
import { Recorder, workDir } from './rec'

// D-01: `gc --repack` stores old versions of a large (chunked) file as differences from the
// next newer one. CLI only. The words checked here are the ones MaintenanceView shows; the
// mocked spec and a Rust test pin the GUI side to the same text.

const out = (r: { stdout: string; stderr: string }) => `${r.stdout}\n${r.stderr}`.trim()

test('D-01 gc --repack: large files stored as differences, freed, read back', async () => {
  const rec = await Recorder.start('D-01', 'gc-large-differences')
  const repo = workDir('D-01')
  rmSync(repo, { recursive: true, force: true })
  mkdirSync(repo, { recursive: true })
  const sh = (args: string[]) => rec.cli(repo, args, { quietFrame: true })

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

  const prev = await sh(['gc', '--repack', '--dry-run'])
  rec.check(prev.code === 0 && !/Large files stored as differences/.test(out(prev)), 'a preview converts nothing', out(prev).slice(-160))

  const run = await sh(['--machine', 'gc', '--repack', '--yes'])
  let d: Record<string, unknown> = {}
  try { d = (JSON.parse(run.stdout) as { data: Record<string, unknown> }).data } catch { /* reported below */ }
  rec.check(run.code === 0 && d.large_stored_as_differences === 2, '--machine: 2 large files stored as differences', JSON.stringify(d).slice(0, 300))
  rec.check(Number(d.large_bytes_freed) > 0 && d.chunk_sweep_skipped === false, '--machine: bytes freed, sweep not skipped', `freed ${String(d.large_bytes_freed)}`)

  const again = await sh(['gc', '--repack', '--yes'])
  rec.check(again.code === 0 && !/Large files stored as differences/.test(out(again)), 'a second run has nothing new to convert', out(again).slice(-160))

  const human = await sh(['gc', '--repack', '--dry-run'])
  rec.check(human.code === 0, 'a later preview still works', out(human).slice(-120))

  const fsck = await sh(['fsck', '--full'])
  rec.check(fsck.code === 0, 'fsck is clean after the conversion', out(fsck).slice(-160))

  // Every version reads back byte for byte (reset walks the history).
  for (const i of [1, 0]) {
    const r = await sh(['reset', '--hard', 'HEAD~1'])
    const same = r.code === 0 && readFileSync(join(repo, 'clip.bin')).equals(versions[i])
    rec.check(same, `version ${i + 1} restores byte for byte`, `exit ${r.code}`)
  }
  await rec.finish()
})
