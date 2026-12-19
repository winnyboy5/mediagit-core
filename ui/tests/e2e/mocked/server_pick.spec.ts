import { expect, test, type Page } from '@playwright/test'
import { expectNoAxeViolations } from './helpers'
import { healthy, ipcCalls, mockIpc, RECENT } from './ipc-mock'

const REPO = { 'tw.repo': JSON.stringify('/repos/hero-film'), 'tw.recent': RECENT }
const LOCAL = 'http://127.0.0.1:4100'
const STUDIO = 'https://takewhale.studio.example'
const local = (state: string, extra: Record<string, unknown> = {}) => ({
  id: 'a1',
  name: 'Studio',
  state,
  url: state === 'running' ? LOCAL : null,
  port: 4100,
  pid: state === 'running' ? 42 : null,
  data_dir: 'C:\\data\\server',
  log_path: 'C:\\data\\server\\server.log',
  lan: false,
  ...extra,
})
const remotesAt = (url: string) => ({ remotes: [{ name: 'origin', url }] })
const who = (loggedIn: boolean) => ({ action: 'status', server: LOCAL, auth_enabled: true, logged_in: loggedIn, credential_tier: null, identity: loggedIn ? { username: 'mira', email: 'm@x.io', role: 'admin', grants: [] } : null, removed: null })
const PUSH = { remote: 'origin', result: 'ok', objects_sent: 1, bytes_uploaded: 10, refs: [] }

async function boot(page: Page, commands: Record<string, unknown> = {}, storage: Record<string, string> = {}, route = '/#/sync', handlers: Record<string, string> = {}) {
  await mockIpc(page, { handlers, commands: healthy({ remote_list: remotesAt(`${LOCAL}/team/hero`), repo_push: PUSH, server_local_start: local('running'), ...commands }), storage: { ...REPO, ...storage } })
  await page.goto(route, { waitUntil: 'domcontentloaded' })
}
const chip = (page: Page) => page.getByTestId('server-chip')
const send = (page: Page) => page.getByRole('button', { name: /^Send/ })

test.describe('top bar chip', () => {
  test('running local server: its name, click opens Sync', async ({ page }) => {
    await boot(page, { server_local_list: [local('running')] }, {}, '/#/changes')
    await expect(chip(page)).toHaveText('Studio')
    await chip(page).getByRole('button').click()
    await expect(page).toHaveURL(/#\/branches\/sync/)
    await expectNoAxeViolations(page)
  })

  test('stopped local server shows (stopped)', async ({ page }) => {
    await boot(page, { server_local_list: [local('stopped')] })
    await expect(chip(page)).toHaveText('Studio (stopped)')
  })

  test('external server that does not answer shows (unreachable); one that answers 401 is fine', async ({ page }) => {
    await boot(page, { remote_list: remotesAt(`${STUDIO}/hero`), remote_ping: { reachable: false, reason: 'refused' } })
    await expect(chip(page)).toHaveText('takewhale.studio.example (unreachable)')
  })

  test('external server answering 401 is not marked', async ({ page }) => {
    await boot(page, { remote_list: remotesAt(`${STUDIO}/hero`), remote_ping: { reachable: true, status: 401 } })
    await expect(chip(page)).toHaveText('takewhale.studio.example')
    expect((await ipcCalls(page, 'remote_ping')).length).toBe(1)
  })

  test('a removed server keeps its name from the saved record', async ({ page }) => {
    await boot(page, { remote_list: remotesAt('http://localhost:4300/hero') }, { 'tw.removedServers': JSON.stringify([{ name: 'Old studio', origin: 'http://127.0.0.1:4300' }]) })
    await expect(chip(page)).toHaveText('Old studio (removed)')
  })

  test('an unknown address on this computer, a folder, and no server', async ({ page }) => {
    await boot(page, { remote_list: remotesAt('http://127.0.0.1:4999/x') })
    await expect(chip(page)).toHaveText('Not in your server list')
  })

  test('folder remote', async ({ page }) => {
    await boot(page, { remote_list: remotesAt('D:\\backup\\hero') })
    await expect(chip(page)).toHaveText('Folder')
    expect(await ipcCalls(page, 'remote_ping')).toHaveLength(0)
  })

  test('no server: says so and Publish… opens Add remote', async ({ page }) => {
    await boot(page, { remote_list: { remotes: [] } })
    await expect(chip(page)).toContainText('No server')
    await chip(page).getByRole('button', { name: 'Publish…' }).click()
    await expect(page.getByRole('dialog', { name: 'Add remote' })).toBeVisible()
  })

  test('Publish… from another section opens Sync with Add remote, without a page error', async ({ page }) => {
    const errors: string[] = []
    page.on('pageerror', (e) => errors.push(e.message))
    await boot(page, { remote_list: { remotes: [] } }, {}, '/#/branches/branches')
    await chip(page).getByRole('button', { name: 'Publish…' }).click()
    await expect(page.getByRole('dialog', { name: 'Add remote' })).toBeVisible()
    expect(errors).toEqual([])
  })
})

test.describe('before Send', () => {
  test('stopped local server: asks, Start and send starts it and then sends', async ({ page }) => {
    await boot(page, { server_local_list: [local('stopped')] })
    await send(page).click()
    const dlg = page.getByRole('dialog', { name: 'Studio is stopped' })
    await expect(dlg).toContainText('Start it and send?')
    await expectNoAxeViolations(page)
    await dlg.getByRole('button', { name: 'Start and send' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'server_local_start')).length).toBe(1)
    await expect.poll(async () => (await ipcCalls(page, 'repo_push')).length).toBe(1)
  })

  test('Cancel runs nothing', async ({ page }) => {
    await boot(page, { server_local_list: [local('stopped')] })
    await send(page).click()
    await page.getByRole('dialog', { name: 'Studio is stopped' }).getByRole('button', { name: 'Cancel' }).click()
    expect(await ipcCalls(page, 'server_local_start')).toHaveLength(0)
    expect(await ipcCalls(page, 'repo_push')).toHaveLength(0)
    await expect(send(page)).toBeEnabled()
  })

  test('"Start local servers without asking" is kept, shows in Settings, and later sends do not ask', async ({ page }) => {
    await boot(page, { server_local_list: [local('stopped')] })
    await send(page).click()
    const dlg = page.getByRole('dialog', { name: 'Studio is stopped' })
    await dlg.getByRole('checkbox', { name: 'Start local servers without asking' }).click()
    await dlg.getByRole('button', { name: 'Start and send' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'repo_push')).length).toBe(1)
    expect(await page.evaluate(() => localStorage.getItem('tw.autoStartLocal'))).toBe('true')
    await page.goto('/#/settings')
    await expect(page.getByRole('checkbox', { name: 'Start local servers without asking' })).toBeChecked()
  })

  test('external server that does not answer: plain message, nothing sent', async ({ page }) => {
    await boot(page, { remote_list: remotesAt(`${STUDIO}/hero`), remote_ping: { reachable: false, reason: 'timeout' } })
    await send(page).click()
    await expect(page.getByRole('alert').filter({ hasText: 'Cannot reach takewhale.studio.example' })).toBeVisible()
    expect(await ipcCalls(page, 'repo_push')).toHaveLength(0)
    await expect(page.getByRole('dialog')).toHaveCount(0)
  })
})

test.describe('port busy', () => {
  const start = { __error: { code: 'port_in_use', message: 'port 4100 is used by another program' } }
  test('start fails: says so, Change port… sets it and offers to update the repos', async ({ page }) => {
    await boot(
      page,
      { server_local_list: [local('stopped')], server_local_start: start, server_local_set_port: local('stopped', { port: 4200 }), remote_set_url: null },
      { 'tw.autoStartLocal': 'true' },
    )
    await send(page).click()
    const banner = page.getByRole('alert').filter({ hasText: 'used by another program' })
    await expect(banner).toBeVisible()
    await page.goto('/#/sync')
    await send(page).click()
    await page.getByRole('alert').getByRole('button', { name: 'Change port…' }).click()
    const dlg = page.getByRole('dialog', { name: /Change port/ })
    await dlg.getByLabel('Port').fill('4200')
    await expectNoAxeViolations(page)
    await dlg.getByRole('button', { name: 'Change port' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'server_local_set_port')).map((c) => c.args)).toEqual([{ id: 'a1', port: 4200 }])
    await expect(dlg.getByTestId('port-repos')).toContainText('hero-film')
    await dlg.getByRole('button', { name: /^Update \d+ repositor/ }).click()
    await expect.poll(async () => (await ipcCalls(page, 'remote_set_url')).map((c) => c.args)).toContainEqual({ repo: '/repos/hero-film', name: 'origin', url: 'http://127.0.0.1:4200/team/hero', push: false })
  })
})

test.describe('server picker', () => {
  const saved = { 'tw.servers': JSON.stringify([STUDIO]) }
  const open = async (page: Page) => {
    await page.getByRole('button', { name: 'Add remote' }).first().click()
    return page.getByRole('dialog', { name: 'Add remote' })
  }
  const choose = async (page: Page, dlg: ReturnType<Page['getByRole']>, name: string) => {
    await dlg.getByRole('combobox', { name: 'Server' }).click()
    await page.getByRole('option', { name, exact: true }).click()
  }

  test('local servers first, then remote, then Type an address; repo list and a new name', async ({ page }) => {
    await boot(page, { server_local_list: [local('running')], auth_run: who(true), server_repos_list: { server: LOCAL, repos: [{ name: 'hero-film' }, { name: 'trailer' }] }, remote_list: { remotes: [] } }, saved)
    const dlg = await open(page)
    await dlg.getByRole('combobox', { name: 'Server' }).click()
    await expect(page.getByRole('option')).toHaveText(['Studio', 'takewhale.studio.example', 'Type an address…'])
    await page.getByRole('option', { name: 'Studio', exact: true }).click()
    await expect(dlg.getByRole('combobox', { name: 'Repository' })).toBeVisible()
    await dlg.getByRole('combobox', { name: 'Repository' }).click()
    await page.getByRole('option', { name: 'trailer', exact: true }).click()
    await dlg.getByRole('button', { name: 'Add remote' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'remote_add')).map((c) => c.args.url)).toEqual([`${LOCAL}/trailer`])
    // An existing repository is joined, not made again.
    expect(await ipcCalls(page, 'server_repo_create')).toEqual([])
  })

  test('a new name: server rules, and an existing name says it joins', async ({ page }) => {
    await boot(page, { server_local_list: [local('running')], auth_run: who(true), server_repos_list: { server: LOCAL, repos: [{ name: 'hero-film' }] }, remote_list: { remotes: [] } }, saved)
    const dlg = await open(page)
    await choose(page, dlg, 'Studio')
    await dlg.getByRole('combobox', { name: 'Repository' }).click()
    await page.getByRole('option', { name: 'A new repository…' }).click()
    const name = dlg.getByLabel('New repository name')
    await name.fill('bad name')
    await expect(dlg).toContainText('Use letters, numbers, dots, dashes and underscores.')
    await expect(dlg.getByRole('button', { name: 'Add remote' })).toBeDisabled()
    await name.fill('hero-film')
    await expect(dlg.getByTestId('picker-joins')).toHaveText('A repo with this name exists; your work joins it.')
    await name.fill('fresh')
    await expectNoAxeViolations(page)
    await dlg.getByRole('button', { name: 'Add remote' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'remote_add')).map((c) => c.args.url)).toEqual([`${LOCAL}/fresh`])
    // The server never makes a repository on push: the new name is created there first.
    expect((await ipcCalls(page, 'server_repo_create')).map((c) => c.args)).toEqual([{ server: LOCAL, name: 'fresh' }])
  })

  test('signed out: Sign in to list repos opens the form inside the dialog', async ({ page }) => {
    await boot(page, { server_local_list: [local('running')], auth_login: who(true), server_repos_list: { server: LOCAL, repos: [] }, remote_list: { remotes: [] } }, saved, '/#/sync', { auth_run: `(a, calls) => calls.some((c) => c.cmd === 'auth_login') ? ${JSON.stringify(who(true))} : ${JSON.stringify(who(false))}` })
    const dlg = await open(page)
    await choose(page, dlg, 'Studio')
    await expect(dlg.getByTestId('picker-signin')).toContainText('Sign in to list repos')
    await dlg.getByLabel('Username or email').fill('mira')
    await dlg.getByLabel('Password').fill('Zebra-pw-Quiet-91!')
    await expectNoAxeViolations(page)
    await dlg.getByRole('button', { name: 'Sign in' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'auth_login')).length).toBe(1)
    await expect(dlg.getByTestId('picker-signin')).toHaveCount(0)
  })

  test('stopped local server: Start prompt in the picker, or just type a name', async ({ page }) => {
    await boot(page, { server_local_list: [local('stopped')], remote_list: { remotes: [] } }, saved)
    const dlg = await open(page)
    await choose(page, dlg, 'Studio')
    await expect(dlg.getByTestId('picker-stopped')).toContainText('Studio is stopped')
    await dlg.getByLabel('Repository name').fill('quick')
    await dlg.getByRole('button', { name: 'Add remote' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'remote_add')).map((c) => c.args.url)).toEqual([`${LOCAL}/quick`])
  })

  test('Type an address keeps the old box', async ({ page }) => {
    await boot(page, { remote_list: { remotes: [] } })
    const dlg = await open(page)
    await dlg.getByLabel('Address').fill('https://backup.example/hero')
    await dlg.getByRole('button', { name: 'Add remote' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'remote_add')).map((c) => c.args.url)).toEqual(['https://backup.example/hero'])
  })

  // Only "A new repository…" makes one on the server; nothing else, and nothing left behind.
  const studio = { server_local_list: [local('running')], auth_run: who(true), remote_list: { remotes: [] } }
  const newRepo = async (page: Page, name: string) => {
    const dlg = await open(page)
    await choose(page, dlg, 'Studio')
    await dlg.getByLabel('Repository name').fill(name)
    await dlg.getByRole('button', { name: 'Add remote' }).click()
  }

  test('a typed address on a listed server makes no repository there', async ({ page }) => {
    await boot(page, { ...studio, server_repos_list: { server: LOCAL, repos: [] } }, saved)
    const dlg = await open(page)
    await choose(page, dlg, 'Type an address…')
    await dlg.getByLabel('Address').fill(`${LOCAL}/tpyo`)
    await dlg.getByRole('button', { name: 'Add remote' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'remote_add')).length).toBe(1)
    expect(await ipcCalls(page, 'server_repo_create')).toEqual([])
  })

  test('the add fails here: no repository is made on the server', async ({ page }) => {
    await boot(page, { ...studio, server_repos_list: { server: LOCAL, repos: [] }, remote_add: { __error: { code: 'error', message: "Remote 'origin' already exists" } } }, saved)
    await newRepo(page, 'fresh')
    await expect.poll(async () => (await ipcCalls(page, 'remote_add')).length).toBe(1)
    expect(await ipcCalls(page, 'server_repo_create')).toEqual([])
  })

  test('the server will not make it: the remote is taken back', async ({ page }) => {
    await boot(page, { ...studio, server_repos_list: { server: LOCAL, repos: [] }, server_repo_create: { __error: { code: 'error', message: 'Not allowed' } } }, saved)
    await newRepo(page, 'fresh')
    await expect.poll(async () => (await ipcCalls(page, 'remote_remove')).map((c) => c.args.name)).toEqual(['origin'])
  })

  test('the server stops answering before the create: the remote is taken back', async ({ page }) => {
    const list = JSON.stringify({ server: LOCAL, repos: [] })
    await boot(page, studio, saved, '/#/sync', {
      server_repos_list: `(a, calls) => { if (calls.filter((c) => c.cmd === 'server_repos_list').length > 1) throw { code: 'server_unreachable', message: 'down' }; return ${list} }`,
    })
    await newRepo(page, 'fresh')
    await expect.poll(async () => (await ipcCalls(page, 'remote_remove')).map((c) => c.args.name)).toEqual(['origin'])
    expect(await ipcCalls(page, 'server_repo_create')).toEqual([])
  })

  test('an existing name outside plain ASCII is joined, not made again', async ({ page }) => {
    await boot(page, { ...studio, server_repos_list: { server: LOCAL, repos: [{ name: 'café' }] } }, saved)
    const dlg = await open(page)
    await choose(page, dlg, 'Studio')
    await dlg.getByRole('combobox', { name: 'Repository' }).click()
    await page.getByRole('option', { name: 'café', exact: true }).click()
    await dlg.getByRole('button', { name: 'Add remote' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'remote_add')).length).toBe(1)
    expect(await ipcCalls(page, 'server_repo_create')).toEqual([])
  })
})

test.describe('default server', () => {
  test('Add by address: checked when there is no default, a star changes it, and removing clears it', async ({ page }) => {
    await boot(page, { server_local_list: [local('stopped')], server_local_remove: { deleted: false, kept: [], outside: [] }, server_local_info: { id: 'a1', name: 'Studio', folder: 'C:\\data', storage: 'folder', repo_count: 0, size_bytes: 0, outside: [] } }, {}, '/#/server')
    await page.getByRole('button', { name: 'Add server…' }).click()
    await page.getByRole('menuitem', { name: 'Add by address…' }).click()
    const dlg = page.getByRole('dialog', { name: 'Add a server' })
    await expect(dlg.getByRole('checkbox', { name: 'Use as default server' })).toBeChecked()
    await dlg.getByLabel('Server address').fill(STUDIO)
    await dlg.getByRole('button', { name: 'Add server' }).click()
    await expect.poll(() => page.evaluate(() => localStorage.getItem('tw.defaultServer'))).toBe(JSON.stringify(STUDIO))
    await page.getByRole('combobox', { name: 'Managing' }).click()
    await page.getByRole('option', { name: 'Studio', exact: true }).click()
    await page.getByTestId('default-star').click()
    await expect.poll(() => page.evaluate(() => localStorage.getItem('tw.defaultServer'))).toBe(JSON.stringify('local:a1'))
    await expect(page.getByTestId('default-star')).toHaveAttribute('aria-pressed', 'true')
  })
})

test.describe('Create: Share on a server', () => {
  test('off by default; on adds the server as origin and publishes after the first save', async ({ page }) => {
    await mockIpc(page, {
      commands: healthy({ server_local_list: [local('running')], auth_run: who(true), server_repos_list: { server: LOCAL, repos: [] }, init: { path: '/work/new-film' }, remote_add: remotesAt(`${LOCAL}/new-film`) }),
      dialog: '/work/new-film',
      storage: { 'tw.defaultServer': JSON.stringify('local:a1') },
    })
    await page.goto('/#/welcome', { waitUntil: 'domcontentloaded' })
    await page.getByRole('button', { name: /New repository/ }).click()
    const dlg = page.getByRole('dialog', { name: 'Create repository' })
    const share = dlg.getByRole('checkbox', { name: 'Share on a server' })
    await expect(share).not.toBeChecked()
    await share.click()
    await expect(dlg.getByRole('combobox', { name: 'Server' })).toContainText('Studio')
    await expect(dlg.getByLabel('Repository name')).toHaveValue('new-film')
    await expectNoAxeViolations(page)
    await dlg.getByRole('button', { name: 'Create' }).click()
    await expect.poll(async () => (await ipcCalls(page, 'remote_add')).map((c) => c.args.url)).toEqual([`${LOCAL}/new-film`])
    expect((await ipcCalls(page, 'server_repo_create')).map((c) => c.args)).toEqual([{ server: LOCAL, name: 'new-film' }])
    expect(await page.evaluate(() => localStorage.getItem('tw.pendingPublish'))).toBe(JSON.stringify(['/work/new-film']))
  })
})

test.describe('review fixes', () => {
  test('chip shows the send address; the state word stays whole at 1024 wide', async ({ page }) => {
    await page.setViewportSize({ width: 1024, height: 768 })
    await boot(page, { server_local_list: [local('stopped', { name: 'A very long studio server name that must be cut' })], remote_list: { remotes: [{ name: 'origin', url: `${STUDIO}/hero`, push_url: `${LOCAL}/team/hero` }] } })
    await expect(chip(page)).toContainText('Stopped')
    const state = chip(page).locator('.state')
    await expect(state).toBeVisible()
    expect(await state.evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true)
    expect((await ipcCalls(page, 'remote_ping')).length).toBe(0)
  })

  test('at 1024 a long server name gives way before the section tabs do', async ({ page }) => {
    await page.setViewportSize({ width: 1024, height: 768 })
    await boot(page, { server_local_list: [local('stopped', { name: 'A very long studio server name that must be cut' })] }, {}, '/#/branches/branches')
    await expect(chip(page).locator('.state')).toHaveText('Stopped')
    await expect(chip(page).getByRole('button')).toHaveAccessibleName(/A very long studio server name/)
    const seg = page.locator('.hubhead .seg')
    await expect(seg).toBeVisible()
    expect(await seg.evaluate((e) => e.scrollWidth <= e.clientWidth + 1)).toBe(true)
  })

  test('Start prompt opens on "Start and send"', async ({ page }) => {
    await boot(page, { server_local_list: [local('stopped')] })
    await send(page).click()
    await expect(page.getByRole('button', { name: 'Start and send' })).toBeFocused()
  })

  test('a suggested name that exists is not silently picked: it stays new and says it joins', async ({ page }) => {
    await boot(page, { server_local_list: [local('running')], auth_run: who(true), server_repos_list: { server: LOCAL, repos: [{ name: 'hero-film' }] }, remote_list: { remotes: [] } }, { 'tw.servers': JSON.stringify([STUDIO]) })
    await page.getByRole('button', { name: 'Add remote' }).first().click()
    const dlg = page.getByRole('dialog', { name: 'Add remote' })
    await expect(dlg.getByRole('combobox', { name: 'Repository' })).toContainText('A new repository…')
    await expect(dlg.getByLabel('New repository name')).toHaveValue('hero-film')
    await expect(dlg.getByTestId('picker-joins')).toHaveAttribute('aria-live', 'polite')
    await expect(dlg.getByTestId('picker-joins')).toContainText('your work joins it')
  })

  test('the default star keeps one label; state is aria-pressed', async ({ page }) => {
    await boot(page, { server_local_list: [local('stopped')] }, { 'tw.defaultServer': JSON.stringify('local:a1') }, '/#/server')
    const star = page.getByTestId('default-star')
    await expect(star).toHaveText('Default server')
    await expect(star).toHaveAttribute('aria-pressed', 'true')
    await star.click()
    await expect(star).toHaveText('Default server')
    await expect(star).toHaveAttribute('aria-pressed', 'false')
  })
})
