import { expect, type Locator, type Page } from '@playwright/test'
import { join, resolve } from 'node:path'
import { WORK } from './env'

// Shared GUI helpers for the live QA cases.

/**
 * The native folder picker cannot be driven over CDP. Answer the dialog plugin's IPC call
 * from the page instead (same trick as tests/e2e/real/w2.spec.ts). `dir = null` = user cancelled.
 * Every later picker call gets this answer until it is set again.
 */
export async function answerPicker(page: Page, dir: string | null) {
  await page.evaluate((d) => {
    const w = window as unknown as { fetch: typeof fetch; __qaRealFetch?: typeof fetch; __qaPick: string | null; __qaPickHits: number }
    w.__qaPick = d
    w.__qaPickHits = 0
    if (w.__qaRealFetch) return
    w.__qaRealFetch = w.fetch.bind(window)
    w.fetch = (input, init) => {
      if (String(input instanceof Request ? input.url : input).includes('plugin%3Adialog')) {
        w.__qaPickHits++
        return Promise.resolve(new Response(JSON.stringify(w.__qaPick), { headers: { 'Content-Type': 'application/json', 'Tauri-Response': 'ok' } }))
      }
      return w.__qaRealFetch!(input, init)
    }
  }, dir)
}

export const pickerHits = (page: Page) => page.evaluate(() => (window as unknown as { __qaPickHits: number }).__qaPickHits)

/** Dismiss every open toast and wait until none is left (reka pauses a hovered toast's timer, so it would cover the toolbar forever). Never throws. */
export async function dismissToasts(page: Page) {
  const toasts = page.locator('.tw-toast')
  await page.mouse.move(0, 0).catch(() => {})
  for (const b of await toasts.getByRole('button', { name: 'Dismiss' }).all()) await b.click({ timeout: 1000 }).catch(() => {})
  await expect(toasts).toHaveCount(0, { timeout: 3000 }).catch(() => {})
}

/** Navigate by hash route (`welcome`, `files/changes`, `settings/maintenance`...). */
export async function go(page: Page, path: string) {
  await page.evaluate((p) => { window.location.hash = `#/${p}` }, path)
  await page.waitForTimeout(250)
}

/** Back to a clean Welcome screen with no open repository. Recents are kept unless `clearRecent`. */
export async function toWelcome(page: Page, clearRecent = false) {
  await page.evaluate(async (clear) => {
    // R-03: the app prefers the desktop side's last-repo record on reload.
    await (window as unknown as { __TAURI_INTERNALS__: { invoke(c: string, a: unknown): Promise<unknown> } }).__TAURI_INTERNALS__.invoke('last_repo_set', { repo: null })
    localStorage.removeItem('tw.repo')
    if (clear) localStorage.removeItem('tw.recent')
    window.location.hash = '#/welcome'
  }, clearRecent)
  await page.reload()
  await page.getByRole('heading', { name: 'Welcome' }).waitFor()
}

/** Ask the app to refresh the way a window focus does. */
export const refocus = (page: Page) => page.evaluate(() => window.dispatchEvent(new Event('focus')))

/** Text of every visible alert, toast and error panel: for the "plain words" review. */
export async function visibleErrors(page: Page): Promise<string[]> {
  return page.evaluate(() =>
    [...document.querySelectorAll('[role="alert"], [role="status"], .toast, .error-state, .fail')]
      .map((e) => (e as HTMLElement).innerText.trim())
      .filter(Boolean),
  )
}

/** Open a repository through the Welcome recent list (the picker-free path a user also has). */
export async function openRepo(page: Page, path: string) {
  const name = path.split(/[\\/]/).pop()!
  await page.evaluate(async ([p, n]) => {
    await (window as unknown as { __TAURI_INTERNALS__: { invoke(c: string, a: unknown): Promise<unknown> } }).__TAURI_INTERNALS__.invoke('last_repo_set', { repo: null })
    localStorage.removeItem('tw.repo')
    const list = JSON.parse(localStorage.getItem('tw.recent') ?? '[]') as { path: string }[]
    localStorage.setItem('tw.recent', JSON.stringify([{ path: p, name: n, openedAt: Date.now() }, ...list.filter((r) => r.path !== p)]))
    window.location.hash = '#/welcome'
  }, [path, name] as const)
  await page.reload()
  await page.getByTestId('recent-list').locator('button.open', { hasText: name }).first().click()
  await page.getByRole('navigation', { name: 'Main' }).waitFor({ timeout: 30_000 })
}

export const flat = (s: string) => s.replace(/\n+/g, ' / ')

/** Pick an option of one of the app's Select fields (label text, then the option). */
export async function choose(page: Page, label: string, option: RegExp | string, settle = 1500) {
  await page.locator('.field').filter({ has: page.locator('label', { hasText: new RegExp(`^${label}$`) }) }).locator('.trigger').last().click()
  await page.waitForTimeout(400)
  await page.getByRole('option', { name: option }).first().click()
  await page.waitForTimeout(settle)
}

/** Read one expression of a Pinia store (`s` is the store). */
export const store = <T>(page: Page, id: string, expr: string) =>
  page.evaluate(([i, e]) => {
    const app = (document.querySelector('#app') as unknown as { __vue_app__: { config: { globalProperties: { $pinia: { _s: Map<string, Record<string, unknown>> } } } } }).__vue_app__
    const s = app.config.globalProperties.$pinia._s.get(i!)
    return s ? (JSON.parse(JSON.stringify(new Function('s', `return ${e}`)(s) ?? null)) as unknown) : '(no store)'
  }, [id, expr] as const) as Promise<T>

export const dialogText = async (page: Page) => flat(await page.locator('[role="dialog"], [role="alertdialog"]').last().innerText().catch(() => '(no dialog)'))

/** Row menu: open "Actions for <name>" and click the item. */
export async function rowMenu(page: Page, name: string, item: RegExp) {
  await page.getByRole('button', { name: `Actions for ${name}`, exact: true }).click()
  await page.waitForTimeout(400)
  await page.getByRole('menuitem', { name: item }).click()
  await page.waitForTimeout(700)
}

export interface ProgressSample { t: number; files: string; bytes: string; rate: string; eta: string; bar: string | null; pill: string }

/** Read the header activity pill once. Empty strings mean the element is not on screen. */
export function sampleProgress(page: Page, t0: number): Promise<ProgressSample> {
  return page.evaluate((start) => {
    const txt = (id: string) => (document.querySelector(`[data-testid="${id}"]`) as HTMLElement | null)?.innerText.trim() ?? ''
    const bar = document.querySelector('[role="progressbar"]')
    const pill = (document.querySelector('[data-activity-pill]') as HTMLElement | null)?.innerText.replace(/\s+/g, ' ').trim() ?? ''
    return { t: Date.now() - start, files: txt('pill-files'), bytes: txt('pill-bytes'), rate: txt('pill-rate'), eta: txt('pill-eta'), bar: bar ? String((100 * Number(bar.getAttribute('aria-valuenow'))) / (Number(bar.getAttribute('aria-valuemax')) || 100)) : null, pill }
  }, t0)
}

/** "1.2 GB" / "340 MB of 2.3 GB" to bytes done (first number). NaN when unreadable. */
export function parseBytes(s: string): number {
  const m = s.match(/([\d.,]+)\s*(B|KB|MB|GB|TB|KiB|MiB|GiB)/i)
  if (!m) return NaN
  const mult: Record<string, number> = { b: 1, kb: 1e3, mb: 1e6, gb: 1e9, tb: 1e12, kib: 1024, mib: 1024 ** 2, gib: 1024 ** 3 }
  return Number(m[1]!.replace(',', '')) * mult[m[2]!.toLowerCase()]!
}

/** Name of the local server the QA cases make from the app (several local servers can be listed, so a case reads its own). */
export const QA_SERVER = 'QA local server'

export interface LocalState { state: string; url: string | null; port: number | null; lan: boolean; data_dir: string }

/** The local server called `name` from the server store's list ({state,url,port,lan,data_dir}), or null while it does not exist. */
export const localServer = (page: Page, name = QA_SERVER) =>
  store<LocalState | null>(page, 'server', `(s.servers || []).filter((x) => x.name === ${JSON.stringify(name)}).map((x) => ({ state: x.state, url: x.url, port: x.port, lan: x.lan, data_dir: x.data_dir }))[0] || null`)

/** The folder of that server (the `\\?\` prefix of a canonical path removed), or `fallback` while it does not exist. */
export async function serverDir(page: Page, fallback: string, name = QA_SERVER) {
  const l = await localServer(page, name)
  return l?.data_dir ? l.data_dir.replace(/^\\\\\?\\/, '') : fallback
}

/** Open the "New local server" dialog: the page button when no server is listed, else Add server… > New local server…. */
export async function openNewServerDialog(page: Page) {
  await dismissToasts(page)
  const empty = page.getByRole('button', { name: 'New local server…' }).first()
  if (await empty.isVisible().catch(() => false)) await empty.click()
  else { await page.getByRole('button', { name: /^Add server/ }).click(); await page.getByRole('menuitem', { name: /^New local server/ }).click() }
  await page.getByRole('dialog').getByRole('button', { name: 'Set up and start' }).waitFor()
  await page.waitForTimeout(300)
}

/** Fill the account fields of the open "New local server" dialog (the folder stays on its default). */
export async function fillNewServer(page: Page, who: { user: string; email: string; pass: string }, name = QA_SERVER) {
  const dlg = page.getByRole('dialog')
  await dlg.getByLabel('Name', { exact: true }).fill(name)
  await dlg.getByLabel('Admin username').fill(who.user); await dlg.getByLabel('Admin email').fill(who.email)
  await dlg.getByLabel('Password', { exact: true }).fill(who.pass); await dlg.getByLabel('Repeat password').fill(who.pass)
}

/**
 * Remove every listed local server together with its data, through the Server page (Overview), so a case starts from "no server".
 * Files are not wiped behind the app's back: the app keeps its list in memory. Returns how many were removed.
 */
export async function clearLocalServers(page: Page): Promise<number> {
  const names = () => store<string[]>(page, 'server', '(s.servers || []).map((x) => x.name)')
  let removed = 0
  for (let i = 0; i < 8; i++) {
    const all = await names()
    if (!Array.isArray(all) || !all.length) break
    let cur = await store<{ name: string; state: string } | null>(page, 'server', 's.local')
    if (!cur) {
      const esc = all[0]!.replace(/[.*+?^$()|[\]{}\\]/g, '\\$&')
      await choose(page, 'Managing', new RegExp(`^${esc}$`), 800)
      cur = await store<{ name: string; state: string } | null>(page, 'server', 's.local')
    }
    if (!cur) throw new Error('clearLocalServers: no local server could be selected')
    // Only ever delete what the harness owns: the app runs with TAKEWHALE_DESKTOP_SERVER_DIR=work/app-server.
    const dir = await serverDir(page, '', cur.name)
    const root = resolve(join(WORK, 'app-server')).toLowerCase() + '\\'
    if (!dir || !resolve(dir).toLowerCase().startsWith(root)) throw new Error(`clearLocalServers: "${cur.name}" lives in "${dir}", outside ${root}; not removing it`)
    if (cur.state === 'elsewhere') throw new Error(`clearLocalServers: "${cur.name}" was started outside the app and cannot be removed here`)
    if (cur.state === 'running') {
      await page.getByRole('button', { name: 'Stop server…' }).click(); await page.waitForTimeout(500)
      await page.getByRole('alertdialog').getByRole('button', { name: 'Stop server', exact: true }).click()
      await page.getByRole('button', { name: 'Start server' }).waitFor({ timeout: 30_000 })
    }
    await page.getByRole('button', { name: 'Remove server…' }).click()
    const dlg = page.getByRole('dialog')
    await dlg.getByLabel(`Type ${cur.name} to confirm`).fill(cur.name)
    await dlg.getByRole('button', { name: 'Remove and delete its data' }).click()
    for (let t = 0; t < 60 && (await names()).length >= all.length; t++) await page.waitForTimeout(500)
    if ((await names()).length >= all.length) throw new Error(`clearLocalServers: "${cur.name}" was not removed: ${await dialogText(page)}`)
    await page.getByRole('button', { name: 'Done', exact: true }).click({ timeout: 1500 }).catch(() => {})
    removed++
    await page.waitForTimeout(500)
  }
  const left = await names()
  if (!Array.isArray(left) || left.length) throw new Error(`clearLocalServers: still listed after 8 tries: ${Array.isArray(left) ? left.join(', ') : String(left)}`)
  return removed
}

/**
 * In a dialog with a server picker (Clone, Share), pick "Type an address…" when local servers are listed, so the
 * address field shows. With no server listed the picker already shows the field; then this does nothing.
 */
export async function typeAddress(page: Page, scope: Locator) {
  const field = scope.locator('.field').filter({ has: page.locator('label', { hasText: /^Server$/ }) })
  if (!(await field.count())) return
  await field.locator('.trigger').last().click()
  await page.getByRole('option', { name: 'Type an address…' }).click()
  await page.waitForTimeout(300)
}

/** The typed-address field of a server picker in `scope`, after switching the picker to "Type an address…". */
export async function addressField(page: Page, scope: Locator, label = 'Address') {
  await typeAddress(page, scope)
  return scope.getByLabel(label)
}
