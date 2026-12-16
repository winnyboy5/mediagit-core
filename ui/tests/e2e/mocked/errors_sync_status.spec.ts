import { expect, test, type Page } from '@playwright/test'
import { fixture, healthy, ipcCalls, ipcRelease, mockIpc, RECENT } from './ipc-mock'

const REPO = { 'mg.repo': JSON.stringify('/repos/hero-film'), 'mg.recent': RECENT, 'mg.changes.mode': JSON.stringify('flat') }

const NO_UPSTREAM = () => {
  const s = fixture<{ branch: object }>('status_populated')
  return { ...s, branch: { ...s.branch, upstream: null } }
}
const sendBtn = (page: Page, name: RegExp | string) => page.getByRole('button', { name })

async function boot(page: Page, path: string, commands: Record<string, unknown> = {}, scripts: Record<string, unknown[]> = {}) {
  await mockIpc(page, { commands: healthy({ remote_list: fixture('remotes'), ...commands }), storage: REPO, scripts: scripts as never })
  await page.goto(`/#${path}`, { waitUntil: 'domcontentloaded' })
}

test.describe('GUI error messages with actions', () => {
  test('author_missing: the page banner offers the form; it saves name and email and retries the save', async ({ page }) => {
    // The first save fails, the retry succeeds.
    await mockIpc(page, {
      commands: healthy({ remote_list: fixture('remotes'), config_list: fixture('config_empty'), config_set: fixture('config_list') }),
      handlers: { repo_commit: `(a, calls) => { if (calls.filter((c) => c.cmd === 'repo_commit').length <= 1) throw { code: 'author_missing', message: 'Author identity is not configured.' }; return { oid: 'abc' } }` },
      storage: REPO,
    })
    await page.goto('/#/changes', { waitUntil: 'domcontentloaded' })
    await page.getByLabel('Message').fill('First')
    await page.getByRole('button', { name: 'Save version' }).click()
    await expect(page.locator('.mg-toast')).toHaveCount(0) // the banner owns this message
    await page.getByRole('alert').filter({ hasText: 'Add your name and email' }).getByRole('button', { name: 'Set name and email' }).click()
    const dlg = page.getByRole('dialog', { name: 'Set your name and email' })
    await dlg.getByLabel('Name').fill('Ada Lovelace')
    await dlg.getByLabel('Email').fill('ada@example.com')
    await dlg.getByRole('button', { name: 'Save and continue' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'config_set')).map((c) => `${c.args.key}=${c.args.value}`)).toEqual(['author.name=Ada Lovelace', 'author.email=ada@example.com'])
    await expect.poll(async () => (await ipcCalls(page, 'repo_commit')).length).toBe(2)
  })

  test('author dialog: focus returns to the opener on cancel, and to Message after a saved retry', async ({ page }) => {
    await mockIpc(page, {
      commands: healthy({ remote_list: fixture('remotes'), config_list: fixture('config_empty'), config_set: fixture('config_list') }),
      handlers: { repo_commit: `(a, calls) => { if (calls.filter((c) => c.cmd === 'repo_commit').length <= 1) throw { code: 'author_missing', message: 'x' }; return { oid: 'abc' } }` },
      storage: REPO,
    })
    await page.goto('/#/changes', { waitUntil: 'domcontentloaded' })
    await page.getByLabel('Message').fill('First')
    await page.getByRole('button', { name: 'Save version' }).click()
    const open = page.getByRole('alert').getByRole('button', { name: 'Set name and email' })
    const dlg = page.getByRole('dialog', { name: 'Set your name and email' })
    await open.click()
    await dlg.getByRole('button', { name: 'Cancel' }).click()
    await expect(dlg).toHaveCount(0)
    await expect(open).toBeFocused()
    await open.click()
    await dlg.getByLabel('Name').fill('Ada')
    await dlg.getByLabel('Email').fill('ada@example.com')
    await dlg.getByRole('button', { name: 'Save and continue' }).click()
    await expect(dlg).toHaveCount(0)
    await expect.poll(async () => (await ipcCalls(page, 'repo_commit')).length).toBe(2)
    await expect(page.getByLabel('Message')).toBeFocused()
  })

  test('no_upstream from the header Send: one toast with Publish branch, which pushes with set-upstream', async ({ page }) => {
    await boot(page, '/changes', {}, {
      repo_push: [
        { reject: { code: 'no_upstream', message: "Branch 'main' is not on the server yet.\n\nRun: takewhale push -u origin main" } },
        { resolve: { remote: 'origin', result: 'pushed', objects_sent: 1, bytes_uploaded: 10 } },
      ],
    })
    await sendBtn(page, /^Send( \d+)?$/).click()
    const toast = page.locator('.mg-toast').filter({ hasText: "Branch 'main' is not on the server yet." })
    await expect(toast).toHaveCount(1)
    const act = toast.getByRole('button', { name: 'Publish branch' })
    expect((await act.boundingBox())!.height).toBeGreaterThanOrEqual(24)
    // readable on the toast surface in both schemes: text vs the button's own background, 4.5:1
    expect(await act.evaluate((el) => {
      const lum = (c: string) => {
        const [r, g, b] = c.match(/[\d.]+/g)!.slice(0, 3).map((v) => { const x = +v / 255; return x <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4 })
        return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!
      }
      const cs = getComputedStyle(el)
      const [a, b] = [lum(cs.color), lum(cs.backgroundColor)].sort((x, y) => y - x)
      return (a! + 0.05) / (b! + 0.05)
    })).toBeGreaterThanOrEqual(4.5)
    await act.click()
    await expect.poll(async () => (await ipcCalls(page, 'repo_push')).length).toBe(2)
    expect((await ipcCalls(page, 'repo_push'))[1]!.args.opts).toMatchObject({ refspecs: ['main'], setUpstream: true })
  })

  test('no_upstream on the Sync page: the page banner (no toast) offers Publish branch', async ({ page }) => {
    await boot(page, '/sync', {}, { repo_push: [{ reject: { code: 'no_upstream', message: "Branch 'main' is not on the server yet." } }, { resolve: { remote: 'origin', result: 'pushed', objects_sent: 1, bytes_uploaded: 10 } }] })
    await sendBtn(page, /^Send( \d+)?$/).click()
    const banner = page.getByRole('alert').filter({ hasText: "Branch 'main' is not on the server yet." })
    await expect(banner).toBeVisible()
    await expect(page.locator('.mg-toast')).toHaveCount(0)
    await banner.getByRole('button', { name: 'Publish branch' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'repo_push')).length).toBe(2)
  })
})

test.describe('Header Send or Publish branch', () => {
  test('a branch with no upstream reads Publish branch and pushes with set-upstream', async ({ page }) => {
    await boot(page, '/changes', { repo_status: NO_UPSTREAM(), repo_push: { remote: 'origin', result: 'pushed', objects_sent: 1, bytes_uploaded: 10 } })
    await expect(sendBtn(page, /^Send/)).toHaveCount(0)
    await sendBtn(page, 'Publish branch').click()
    await expect.poll(async () => (await ipcCalls(page, 'repo_push')).length).toBe(1)
    expect((await ipcCalls(page, 'repo_push'))[0]!.args.opts).toMatchObject({ refspecs: ['main'], setUpstream: true })
  })

  test('a branch with an upstream reads Send and does not publish', async ({ page }) => {
    await boot(page, '/changes', { repo_push: { remote: 'origin', result: 'pushed', objects_sent: 1, bytes_uploaded: 10 } })
    await expect(sendBtn(page, 'Publish branch')).toHaveCount(0)
    await sendBtn(page, /^Send( \d+)?$/).click()
    await expect.poll(async () => (await ipcCalls(page, 'repo_push')).length).toBe(1)
    expect((await ipcCalls(page, 'repo_push'))[0]!.args.opts ?? {}).not.toHaveProperty('setUpstream')
  })
})

test.describe('Top bar during a transfer', () => {
  for (const [w, h] of [[1280, 800], [1024, 768]] as const) {
    test(`${w}x${h}: Send stays fully inside the window while the pill shows a push`, async ({ page }) => {
      await page.setViewportSize({ width: w, height: h })
      const bar = (pos: number) => ({ progress: { id: 1, msg: 'Uploading media', pos, len: 4_000_000_000, unit: 'bytes', done: false } })
      await boot(page, '/sync', {}, { repo_push: [bar(0), { delay: 1100, ...bar(1_000_000_000) }, { delay: 1200, ...bar(2_000_000_000) }, { hold: true }, { resolve: { remote: 'origin', result: 'up_to_date', objects_sent: 0, bytes_uploaded: 0 } }] })
      const send = page.getByRole('group', { name: 'Share work' }).getByRole('button').last()
      await send.click()
      await expect(page.locator('[data-activity-pill]').getByTestId('pill-eta')).toBeVisible()
      const box = (await send.boundingBox())!
      expect(box.x + box.width).toBeLessThanOrEqual(w)
      const geo = await page.evaluate(() => {
        const r = (e: Element) => e.getBoundingClientRect()
        const pill = document.querySelector('[data-activity-pill]')!
        const kids = [...pill.children].filter((c) => getComputedStyle(c).display !== 'none').map((c) => ({ right: r(c).right, text: c.textContent }))
        const bar = pill.querySelector('.mini')
        const btns = [...document.querySelectorAll('[aria-label="Share work"] button')].map((e) => ({ left: r(e).left, clipped: e.scrollWidth > e.clientWidth, text: e.textContent!.trim() }))
        return { pillRight: r(pill).right, barRight: bar ? r(bar).right : 0, kids, btns }
      })
      for (const k of geo.kids) expect(k.right, `child "${k.text}" inside the pill`).toBeLessThanOrEqual(geo.pillRight + 0.5)
      const firstBtn = Math.min(...geo.btns.map((x) => x.left))
      expect(geo.pillRight).toBeLessThanOrEqual(firstBtn)
      expect(geo.barRight).toBeLessThanOrEqual(firstBtn)
      for (const x of geo.btns) expect(x.clipped, `"${x.text}" label fully visible`).toBe(false)
      const pill = page.locator('[data-activity-pill]')
      if (w <= 1100) {
        await expect(pill.getByTestId('pill-rate')).toBeHidden()
        await expect(pill.getByTestId('pill-eta')).toBeVisible()
      }
      await ipcRelease(page)
    })
  }

  test('push shows bytes, rate and time left, and no file count', async ({ page }) => {
    const bar = (pos: number) => ({ progress: { id: 1, msg: 'Uploading media', pos, len: 4_000_000_000, unit: 'bytes', done: false } })
    await boot(page, '/sync', {}, { repo_push: [bar(0), { delay: 1100, ...bar(1_000_000_000) }, { delay: 1200, ...bar(2_000_000_000) }, { hold: true }, { resolve: { remote: 'origin', result: 'up_to_date', objects_sent: 0, bytes_uploaded: 0 } }] })
    await page.getByRole('button', { name: /^Send( \d+)?$/ }).click()
    const pill = page.locator('[data-activity-pill]')
    await expect(pill.getByTestId('pill-bytes')).toHaveText('2.0 GB of 4.0 GB')
    await expect(pill.getByTestId('pill-rate')).toContainText('/s')
    await expect(pill.getByTestId('pill-eta')).toContainText('left')
    await expect(pill.getByTestId('pill-files')).toHaveCount(0)
    await ipcRelease(page)
  })
})

test.describe('Section tabs while a transfer shows', () => {
  const tabs = (page: Page) => page.locator('.hubhead .seg')
  test('1024x768: fade cue while the row overflows, and the active last tab is scrolled fully into view', async ({ page }) => {
    await page.setViewportSize({ width: 1024, height: 768 })
    const bar = (pos: number) => ({ progress: { id: 1, msg: 'Uploading media', pos, len: 4_000_000_000, unit: 'bytes', done: false } })
    await boot(page, '/branches/branches', {}, { repo_push: [bar(0), { delay: 1100, ...bar(1_000_000_000) }, { delay: 1200, ...bar(2_000_000_000) }, { hold: true }] })
    await page.getByRole('group', { name: 'Share work' }).getByRole('button').last().click()
    await expect(page.locator('[data-activity-pill]').getByTestId('pill-eta')).toBeVisible()
    await expect(tabs(page)).toHaveClass(/fade/) // overflowing, more to the right
    await page.evaluate(() => (location.hash = '#/branches/stash'))
    await expect.poll(() => page.evaluate(() => {
      const row = document.querySelector('.hubhead .seg')!.getBoundingClientRect()
      const on = document.querySelector('.hubhead .seg [data-state="on"]')!.getBoundingClientRect()
      return on.left >= row.left && on.right <= row.right
    })).toBe(true)
    await expect(tabs(page)).not.toHaveClass(/fade/) // scrolled to the end
    await ipcRelease(page)
  })
  test('1440x900: the row fits, so no fade', async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 })
    await boot(page, '/branches/stash')
    await expect(tabs(page)).toBeVisible()
    await expect(tabs(page)).not.toHaveClass(/fade/)
  })
})

test.describe('Branches: get branches from server', () => {
  test('the button fetches, then a new server branch appears with its switch button', async ({ page }) => {
    const local = JSON.stringify(fixture<{ current: string; branches: { remote: boolean }[] }>('branches').branches.filter((b) => !b.remote))
    const handler = `(a, calls) => a.remote
      ? { current: null, branches: calls.some((c) => c.cmd === 'repo_fetch') ? [{ name: 'origin/review/new', oid: 'a'.repeat(40), remote: true, upstream: null, ahead: null, behind: null, protected: false }] : [] }
      : { current: 'main', branches: ${local} }`
    await mockIpc(page, { commands: healthy({ remote_list: fixture('remotes'), repo_fetch: fixture('fetch_ok') }), handlers: { branch_list: handler }, storage: REPO })
    await page.goto('/#/branches', { waitUntil: 'domcontentloaded' })
    await expect(page.getByRole('heading', { name: 'Branches', level: 2 })).toBeAttached()
    await expect(page.locator('[data-remote="origin/review/new"]')).toHaveCount(0)
    await page.getByRole('button', { name: 'Get branches from server' }).click()
    const row = page.locator('[data-remote="origin/review/new"]')
    await expect(row).toBeVisible()
    await expect(row.getByRole('button', { name: 'Start working on it' })).toBeEnabled()
    expect(await ipcCalls(page, 'repo_fetch')).toHaveLength(1)
  })
})
