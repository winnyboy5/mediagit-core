import { expect, test, type Page } from '@playwright/test'
import { expectFocusRing, expectNoAxeViolations } from './helpers'
import { fixture, healthy, ipcCalls, ipcRelease, mockIpc, RECENT } from './ipc-mock'

const REPO = { 'mg.repo': JSON.stringify('/repos/hero-film'), 'mg.recent': RECENT }
const card = (page: Page, t: string) => page.locator(`[data-task="${t}"]`)

async function boot(page: Page, commands: Record<string, unknown> = {}, scripts: Record<string, unknown[]> = {}, handlers: Record<string, string> = {}) {
  await mockIpc(page, {
    commands: healthy({ repo_gc: fixture('gc_dry'), repo_fsck: fixture('fsck_ok'), repo_verify: fixture('fsck_ok'), ...commands }),
    scripts: scripts as never,
    handlers,
    storage: REPO,
  })
  await page.goto('/#/maintenance', { waitUntil: 'domcontentloaded' })
  await expect(page.getByRole('heading', { name: 'Maintenance', level: 2 })).toBeVisible()
}

test.describe('Maintenance: states', () => {
  test('idle: three tasks, none run yet; preview is the default for clean-up; no axe violations', async ({ page }) => {
    await boot(page)
    await expect(card(page, 'gc')).toContainText('Never run')
    await expect(card(page, 'gc').getByRole('checkbox', { name: 'Preview only' })).toBeChecked()
    await expect(card(page, 'gc').getByRole('button', { name: 'Preview clean-up' })).toBeEnabled()
    await expect(card(page, 'fsck').getByRole('button', { name: 'Run integrity check' })).toBeEnabled()
    await expect(card(page, 'verify').getByRole('button', { name: 'Verify' })).toBeEnabled()
    await expectNoAxeViolations(page)
  })

  test('a preview reports what would be freed and changes nothing', async ({ page }) => {
    await boot(page)
    await card(page, 'gc').getByRole('button', { name: 'Preview clean-up' }).click()
    const res = page.getByTestId('gc-result')
    await expect(res).toContainText('Preview: this would free 1.3 GB')
    await expect(res).toContainText('5,000')
    await expect(card(page, 'gc')).toContainText('Last run')
    await expectNoAxeViolations(page)
    expect((await ipcCalls(page, 'repo_gc')).map((c) => c.args)).toMatchObject([{ repo: '/repos/hero-film', dryRun: true, confirmed: false, passphrase: null }])
  })

  test('a real clean-up is gated by a confirm dialog and sent as confirmed', async ({ page }) => {
    await boot(page, { repo_gc: fixture('gc_done') })
    await card(page, 'gc').getByRole('checkbox', { name: 'Preview only' }).click()
    await card(page, 'gc').getByRole('button', { name: 'Clean up…' }).click()
    const dlg = page.getByRole('alertdialog')
    await expect(dlg).toContainText('Clean up storage?')
    await expect(dlg).toContainText('cannot be brought back')
    await expectNoAxeViolations(page)
    await dlg.getByRole('button', { name: 'Cancel' }).click()
    expect(await ipcCalls(page, 'repo_gc')).toHaveLength(0)
    await card(page, 'gc').getByRole('button', { name: 'Clean up…' }).click()
    await page.getByRole('alertdialog').getByRole('button', { name: 'Clean up', exact: true }).click()
    await expect(page.getByTestId('gc-result')).toContainText('Freed 1.3 GB')
    expect((await ipcCalls(page, 'repo_gc')).map((c) => c.args)).toMatchObject([{ dryRun: false, confirmed: true }])
  })

  test('packing shows what was packed and how much was stored as differences; a plain run does not', async ({ page }) => {
    await boot(page, { repo_gc: fixture('gc_repacked') })
    await card(page, 'gc').getByRole('checkbox', { name: 'Preview only' }).click()
    await card(page, 'gc').getByRole('button', { name: 'Clean up…' }).click()
    await page.getByRole('alertdialog').getByRole('button', { name: 'Clean up', exact: true }).click()
    const res = page.getByTestId('gc-result')
    await expect(res.locator('dt', { hasText: 'Packed' })).toBeVisible()
    await expect(res.locator('dt', { hasText: 'Stored as differences' }).locator('+ dd')).toHaveText('800')
    await expect(res.locator('dt', { hasText: 'Pack size' }).locator('+ dd')).toHaveText('734 MB')
    await expect(res.locator('dt', { hasText: /^Saved$/ }).locator('+ dd')).toHaveText('300 MB')
    await expect(res.locator('dt', { hasText: 'Loose objects removed' }).locator('+ dd')).toHaveText('1,200')
    await expectNoAxeViolations(page)
  })

  test('large files: stored as differences, bytes freed, why others were kept, sweep skipped', async ({ page }) => {
    await boot(page, { repo_gc: fixture('gc_large') })
    await card(page, 'gc').getByRole('checkbox', { name: 'Preview only' }).click()
    await card(page, 'gc').getByRole('button', { name: 'Clean up…' }).click()
    await page.getByRole('alertdialog').getByRole('button', { name: 'Clean up', exact: true }).click()
    const big = page.getByTestId('gc-large')
    await expect(big.locator('dt', { hasText: 'Large files stored as differences' }).locator('+ dd')).toHaveText('4')
    await expect(big.locator('dt', { hasText: 'Freed from large files' }).locator('+ dd')).toHaveText('503 MB')
    await expect(big.locator('dt', { hasText: 'Large files kept: not on every remote' }).locator('+ dd')).toHaveText('2')
    await expect(big.locator('dt', { hasText: 'Large files kept: chain too long' }).locator('+ dd')).toHaveText('1')
    await expect(big.locator('dt', { hasText: 'Large files kept: no space saved' }).locator('+ dd')).toHaveText('3')
    await expect(page.getByTestId('gc-skipped')).toHaveText('Chunk clean-up skipped: writers are busy. The next clean-up tries again.')
    await expect(page.getByTestId('gc-grace')).toHaveCount(0)
    await expectNoAxeViolations(page)
  })

  test('large files converted but not freed yet: says why, and no skipped line', async ({ page }) => {
    await boot(page, { repo_gc: fixture('gc_large_grace') })
    await card(page, 'gc').getByRole('checkbox', { name: 'Preview only' }).click()
    await card(page, 'gc').getByRole('button', { name: 'Clean up…' }).click()
    await page.getByRole('alertdialog').getByRole('button', { name: 'Clean up', exact: true }).click()
    await expect(page.getByTestId('gc-grace')).toHaveText('Freed after the grace period.')
    await expect(page.getByTestId('gc-skipped')).toHaveCount(0)
  })

  test('a later clean-up that converted nothing still shows what it freed', async ({ page }) => {
    await boot(page, { repo_gc: fixture('gc_large_later') })
    await card(page, 'gc').getByRole('checkbox', { name: 'Preview only' }).click()
    await card(page, 'gc').getByRole('button', { name: 'Clean up…' }).click()
    await page.getByRole('alertdialog').getByRole('button', { name: 'Clean up', exact: true }).click()
    const big = page.getByTestId('gc-large')
    await expect(big.locator('dt', { hasText: 'Freed from large files' }).locator('+ dd')).toHaveText('503 MB')
    await expect(big.locator('dt', { hasText: 'Large files stored as differences' })).toHaveCount(0)
    await expect(page.getByTestId('gc-grace')).toHaveCount(0)
  })

  test('a result with no large-file work has no large-file rows', async ({ page }) => {
    await boot(page)
    await card(page, 'gc').getByRole('button', { name: 'Preview clean-up' }).click()
    await expect(page.getByTestId('gc-result')).toContainText('Objects looked at')
    await expect(page.getByTestId('gc-large')).toHaveCount(0)
    await expect(page.getByTestId('gc-skipped')).toHaveCount(0)
  })

  test('a result with nothing packed has no packing rows', async ({ page }) => {
    await boot(page)
    await card(page, 'gc').getByRole('button', { name: 'Preview clean-up' }).click()
    await expect(page.getByTestId('gc-result')).toContainText('Objects looked at')
    await expect(page.getByTestId('gc-result')).not.toContainText('Stored as differences')
  })

  test('after a preview, "Clean up now" goes through the same confirm', async ({ page }) => {
    await boot(page)
    await card(page, 'gc').getByRole('button', { name: 'Preview clean-up' }).click()
    await page.getByRole('button', { name: 'Clean up now…' }).click()
    await expect(page.getByRole('alertdialog')).toContainText('Clean up storage?')
    expect(await ipcCalls(page, 'repo_gc')).toHaveLength(1)
  })

  test('a clean-up that hit problems lists them', async ({ page }) => {
    await boot(page, { repo_gc: fixture('gc_errors') })
    await card(page, 'gc').getByRole('checkbox', { name: 'Preview only' }).click()
    await card(page, 'gc').getByRole('button', { name: 'Clean up…' }).click()
    await page.getByRole('alertdialog').getByRole('button', { name: 'Clean up', exact: true }).click()
    await expect(page.getByRole('list', { name: 'Clean-up problems' })).toContainText('pack-07.pack: in use')
    await expectNoAxeViolations(page)
  })

  test('busy: determinate progress while running, buttons locked', async ({ page }) => {
    await boot(page, {}, { repo_gc: fixture('gc_progress') })
    await card(page, 'gc').getByRole('button', { name: 'Preview clean-up' }).click()
    const bar = page.getByTestId('gc-progress')
    await expect(bar.getByRole('progressbar')).toHaveAttribute('aria-valuemax', '5000')
    await expect(bar.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '0')
    await expect(card(page, 'fsck').getByRole('button', { name: 'Run integrity check' })).toBeDisabled()
    await expectNoAxeViolations(page)
    await ipcRelease(page)
    await expect(bar.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '2500')
    await ipcRelease(page)
    await expect(bar).toHaveCount(0)
    await expect(page.getByTestId('gc-result')).toBeVisible()
  })

  test('integrity check: healthy result, deep option sent', async ({ page }) => {
    await boot(page)
    await card(page, 'fsck').getByRole('button', { name: 'Run integrity check' }).click()
    const res = page.getByTestId('fsck-result')
    await expect(res).toContainText('No problems found')
    await expect(res).toContainText('48,213')
    await expectNoAxeViolations(page)
    await card(page, 'fsck').getByRole('checkbox', { name: 'Deep check (slow)' }).click()
    await card(page, 'fsck').getByRole('button', { name: 'Run integrity check' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'repo_fsck')).map((c) => (c.args.options as { deep: boolean }).deep)).toEqual([false, true])
  })

  test('integrity check that finds damage lists it, plainly', async ({ page }) => {
    await boot(page, { repo_fsck: fixture('fsck_bad') })
    await card(page, 'fsck').getByRole('button', { name: 'Run integrity check' }).click()
    const res = page.getByTestId('fsck-result')
    await expect(res).toContainText('Problems found')
    await expect(page.getByRole('list', { name: 'Check integrity findings' })).toContainText('does not match its hash')
    await expectNoAxeViolations(page)
  })

  test('busy: the check shows its objects bar', async ({ page }) => {
    await boot(page, {}, { repo_fsck: fixture('fsck_progress') })
    await card(page, 'fsck').getByRole('button', { name: 'Run integrity check' }).click()
    await expect(page.getByTestId('fsck-progress').getByRole('progressbar')).toHaveAttribute('aria-valuemax', '48213')
    await ipcRelease(page)
    await ipcRelease(page)
    await expect(page.getByTestId('fsck-result')).toContainText('No problems found')
  })

  test('verify: quick option sent, result shown', async ({ page }) => {
    await boot(page)
    await card(page, 'verify').getByRole('checkbox', { name: 'Quick check' }).click()
    await card(page, 'verify').getByRole('button', { name: 'Verify' }).click()
    await expect(page.getByTestId('verify-result')).toContainText('No problems found')
    expect((await ipcCalls(page, 'repo_verify')).map((c) => c.args)).toMatchObject([{ options: { quick: true } }])
  })

  test('a failed run is shown plainly and dismissable', async ({ page }) => {
    await boot(page, { repo_verify: { __error: { code: 'error', message: 'Another operation holds the repository lock.' } } })
    await card(page, 'verify').getByRole('button', { name: 'Verify' }).click()
    const alert = page.getByRole('alert')
    await expect(alert).toContainText('Another operation holds the repository lock.')
    await expectNoAxeViolations(page)
    await alert.getByRole('button', { name: 'Dismiss' }).click()
    await expect(alert).toHaveCount(0)
  })

  test('an encrypted repository asks for the passphrase and the check runs again once unlocked', async ({ page }) => {
    const locked = `(a, calls) => { if (!calls.some((c) => c.cmd === 'unlock_repo')) throw { code: 'needs_input', message: 'passphrase needed' }; return ${JSON.stringify(fixture('fsck_ok'))} }`
    await boot(page, {}, {}, { repo_fsck: locked, unlock_repo: '() => null' })
    await card(page, 'fsck').getByRole('button', { name: 'Run integrity check' }).click()
    const dlg = page.getByRole('dialog', { name: 'Unlock this repository' })
    await dlg.getByLabel('Passphrase').fill('tr0ub4dor&3')
    await dlg.getByRole('button', { name: 'Unlock' }).click()
    await expect(page.getByTestId('fsck-result')).toContainText('No problems found')
    expect((await ipcCalls(page, 'unlock_repo')).map((c) => c.args.passphrase)).toEqual(['tr0ub4dor&3'])
    expect((await ipcCalls(page, 'repo_fsck')).map((c) => c.args.passphrase)).toEqual([null, null])
    // The activity list shows labels only, never the passphrase.
    await page.getByRole('button', { name: 'Activity' }).click()
    expect(await page.evaluate(() => document.body.innerText)).not.toContain('tr0ub4dor')
  })

  test('buttons are keyboard reachable with a visible focus ring', async ({ page }) => {
    await boot(page)
    await card(page, 'gc').getByRole('button', { name: 'Preview clean-up' }).focus()
    await expectFocusRing(page)
  })
})

const REPAIR = { ...fixture<Record<string, unknown>>('fsck_ok'), repaired: 3, restored: 2, quarantined: 1, refs_removed: 1, quarantine_count: 1, quarantine_bytes: 2048 }

async function repairNow(page: Page) {
  const c = card(page, 'fsck')
  await c.locator('summary').click()
  await c.getByRole('checkbox', { name: /Try to repair what it finds/ }).click()
  await c.getByRole('checkbox', { name: /Only show what a repair would change/ }).click()
  await c.getByRole('button', { name: 'Repair…' }).click()
  await page.getByRole('alertdialog').getByRole('button', { name: 'Repair', exact: true }).click()
}

test.describe('Maintenance: repair result and quarantine', () => {
  test('a clean repair shows plain counts and the quarantine line', async ({ page }) => {
    await boot(page, { repo_fsck: REPAIR })
    await repairNow(page)
    const res = page.getByTestId('fsck-result')
    await expect(res).toContainText('Repair finished. No problems found')
    await expect(res).toContainText('Restored')
    await expect(res).toContainText('Moved aside (quarantine)')
    await expect(res).toContainText('Broken branch or tag links removed')
    await expect(page.getByTestId('quarantine')).toContainText('It holds 1 copy (2.0 KB). It is kept')
    await expectNoAxeViolations(page)
  })

  test('lost files are never shown as a success, and an empty restore says so', async ({ page }) => {
    await boot(page, { repo_fsck: { ...REPAIR, restored: 0, unrestorable_files: ['art/hero.psd', 'cut/final.mov'], repair_errors: ['could not write pack-03'] } })
    await repairNow(page)
    const res = page.getByTestId('fsck-result')
    await expect(res).toContainText('Nothing could be restored. Some files are lost')
    await expect(res).not.toContainText('No problems found')
    await expect(res.locator('.head2.ok')).toHaveCount(0)
    await expect(page.getByRole('list', { name: 'Files that cannot be restored' })).toContainText('art/hero.psd')
    await expect(page.getByRole('list', { name: 'Repair problems' })).toContainText('could not write pack-03')
    await expectNoAxeViolations(page)
  })

  test('deleting quarantined copies asks first, says count, size and that it cannot be undone', async ({ page }) => {
    await boot(page, { repo_fsck: REPAIR })
    await repairNow(page)
    await page.getByRole('button', { name: 'Delete quarantined copies…' }).click()
    const dlg = page.getByRole('alertdialog')
    await expect(dlg).toContainText('1 copy')
    await expect(dlg).toContainText('2.0 KB')
    await expect(dlg).toContainText('cannot be undone')
    await expectNoAxeViolations(page)
    await dlg.getByRole('button', { name: 'Cancel' }).click()
    expect((await ipcCalls(page, 'repo_fsck')).filter((c) => (c.args.options as { purgeQuarantine?: boolean }).purgeQuarantine)).toHaveLength(0)
  })

  test('confirming sends the purge alone, confirmed, and the line goes away', async ({ page }) => {
    await boot(page, { repo_fsck: REPAIR }, {}, { repo_fsck: `(a) => a.options.purgeQuarantine ? { deleted_count: 1, deleted_bytes: 2048, unrestorable_files: ['art/hero.psd'] } : ${JSON.stringify(REPAIR)}` })
    await repairNow(page)
    // While the delete button exists, it must not sit in a live region.
    await expect(page.getByRole('button', { name: 'Delete quarantined copies…' })).toBeVisible()
    await expect(page.locator('[role=status] button')).toHaveCount(0)
    await page.getByRole('button', { name: 'Delete quarantined copies…' }).click()
    await page.getByRole('alertdialog').getByRole('button', { name: 'Delete copies' }).click()
    const q = page.getByTestId('quarantine')
    await expect(q).toContainText('Deleted 1 copy (2.0 KB) from quarantine')
    await expect(q.getByRole('list', { name: 'Files that can no longer be restored' })).toContainText('art/hero.psd')
    // The repair was clean, but the purge lost files: no success head, and focus lands on the message.
    const res = page.getByTestId('fsck-result')
    await expect(res).toContainText('Some files can no longer be restored')
    await expect(res.locator('.head2.ok')).toHaveCount(0)
    await expect(page.locator('#purged-msg')).toBeFocused()
    await expect(page.getByRole('button', { name: 'Delete quarantined copies…' })).toHaveCount(0)
    const sent = (await ipcCalls(page, 'repo_fsck')).map((c) => c.args.options)
    expect(sent.at(-1)).toMatchObject({ purgeQuarantine: true, confirmed: true })
    expect(sent.at(-1)).not.toHaveProperty('repair', true)
  })

  test('an empty quarantine offers nothing to delete', async ({ page }) => {
    await boot(page)
    await card(page, 'fsck').getByRole('button', { name: 'Run integrity check' }).click()
    await expect(page.getByTestId('fsck-result')).toContainText('No problems found')
    await expect(page.getByTestId('quarantine')).toHaveCount(0)
    await expect(page.getByRole('button', { name: /Delete quarantined copies/ })).toHaveCount(0)
  })

  for (const [name, extra, head] of [
    ['errors', { repair_errors: ['could not write pack-03'] }, 'The repair ran into errors'],
    ['problems', { healthy: false }, 'Problems remain after the repair'],
    ['partly lost', { restored: 2, unrestorable_files: ['art/hero.psd'] }, 'Some files could not be restored'],
  ] as const) {
    test(`a repair that ends with ${name} has its own headline, never a success`, async ({ page }) => {
      await boot(page, { repo_fsck: { ...REPAIR, ...extra } })
      await repairNow(page)
      const res = page.getByTestId('fsck-result')
      await expect(res).toContainText(head)
      await expect(res.locator('.head2.ok')).toHaveCount(0)
    })
  }

  test('the delete action is plain about a single copy', async ({ page }) => {
    await boot(page, { repo_fsck: REPAIR })
    await repairNow(page)
    await expect(page.getByTestId('quarantine')).toContainText('sets damaged data aside')
    await page.getByRole('button', { name: 'Delete quarantined copies…' }).click()
    await expect(page.getByRole('alertdialog')).toContainText('any file that needs it')
  })
})
