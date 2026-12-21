import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import { setActivePinia, createPinia } from 'pinia'
import SettingsView from '../SettingsView.vue'
import { reloadPage } from '@/page'
import { useSession } from '@/stores/session'

vi.mock('@/page', async (original) => ({
  ...(await original<typeof import('@/page')>()),
  reloadPage: vi.fn(),
}))

const STATUS = {
  running: false, lastRun: null, sources: [], motn: null,
  catalogue: { titles: 1, movies: 1, series: 0, embedded: 1 },
}
/** No Plex on this server; SettingsSources.test.ts has one. */
const NO_LINKS = { plexAvailable: false, plex: null, anilist: null }
const ANA = { id: 1, name: 'Ana', admin: true }
const BO = { id: 2, name: 'Bo', admin: false }

let calls: { call: string; body: unknown }[]
let people: unknown[]
let refusal: { status: number; error: string } | null

async function open(admin: boolean, name = admin ? 'Ana' : 'Bo') {
  const session = useSession()
  session.$patch({ state: 'in', name, admin })
  const w = mount(SettingsView, { global: { stubs: { RouterLink: true } } })
  await flushPromises()
  calls = []
  return w
}
type Page = Awaited<ReturnType<typeof open>>

async function submit(w: Page, form: string, fields: Record<string, string>) {
  const f = w.get(`[data-test="${form}"]`)
  for (const [name, value] of Object.entries(fields)) await f.get(`input[name="${name}"]`).setValue(value)
  await f.trigger('submit')
  await flushPromises()
}
async function click(w: Page, selector: string) {
  await w.get(selector).trigger('click')
  await flushPromises()
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.mocked(reloadPage).mockClear()
  calls = []
  people = [ANA, BO]
  refusal = null
  vi.stubGlobal('fetch', vi.fn(async (path: string, init?: RequestInit) => {
    const method = init?.method ?? 'GET'
    calls.push({ call: `${method} ${path}`, body: init?.body ? JSON.parse(init.body as string) : undefined })
    if (path === '/api/sync/status') return new Response(JSON.stringify(STATUS))
    if (path === '/api/connections') return new Response(JSON.stringify(NO_LINKS))
    if (method === 'GET' && path === '/api/users') return new Response(JSON.stringify(people))
    if (refusal) return new Response(JSON.stringify({ error: refusal.error }), { status: refusal.status })
    return new Response(null, { status: 204 })
  }))
})
afterEach(() => {
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe('somebody who is not an admin', () => {
  it('sees neither the people nor Sync now, and does not ask for them', async () => {
    const fetched = vi.mocked(fetch)
    const w = await open(false)
    expect(w.find('[data-test="add-person"]').exists()).toBe(false)
    expect(w.find('[data-test="sync-now"]').exists()).toBe(false)
    expect(fetched.mock.calls.map(([path]) => path)).toEqual(['/api/sync/status', '/api/connections'])
    expect(w.find('[data-test="change-password"]').exists()).toBe(true)
    expect(w.find('[data-test="imdb-file"]').exists()).toBe(true)
  })
})

describe('your account', () => {
  it('changes the password and says what happened to the other devices', async () => {
    const w = await open(false)
    await submit(w, 'change-password', { current: 'old', password: 'a long password', again: 'a long password' })
    expect(calls).toEqual([{ call: 'PUT /api/password', body: { current: 'old', new: 'a long password' } }])
    expect(w.get('[role="status"]').text()).toContain('Your other devices are signed out')
    expect((w.get('input[name="current"]').element as HTMLInputElement).value).toBe('')
  })

  it.each([
    [{ password: 'short', again: 'short' }, null, 'A password needs 10 to 200 characters.', 0],
    [{ password: 'a long password', again: 'another one!' }, null, 'The two passwords are not the same.', 0],
    [{ password: 'a long password', again: 'a long password' }, { status: 403, error: 'wrong_password' },
      'That is not your current password.', 1],
    [{ password: 'a long password', again: 'a long password' }, { status: 400, error: 'same_password' },
      'Choose a password that differs from the current one.', 1],
  ])('explains %j answered with %j', async (fields, answer, message, asked) => {
    const w = await open(false)
    refusal = answer
    await submit(w, 'change-password', { current: 'old', ...fields })
    expect(w.get('[role="alert"]').text()).toBe(message)
    expect(calls).toHaveLength(asked)
    expect(reloadPage).not.toHaveBeenCalled()
  })

  it.each([
    ['sign-out', 'DELETE /api/session'],
    ['sign-out-everywhere', 'DELETE /api/sessions'],
  ])('%s leaves for the sign-in page', async (button, call) => {
    const w = await open(false)
    await click(w, `[data-test="${button}"]`)
    expect(calls.map((c) => c.call)).toEqual([call])
    expect(reloadPage).toHaveBeenCalledTimes(1)
  })

  it('stays when signing out failed', async () => {
    const w = await open(false)
    refusal = { status: 500, error: '' }
    await click(w, '[data-test="sign-out"]')
    expect(reloadPage).not.toHaveBeenCalled()
    expect(w.get('[role="alert"]').text()).toBe('Request failed (HTTP 500)')
  })
})

describe('the people list, for an admin', () => {
  it('shows everybody, and nothing to press on your own row', async () => {
    const w = await open(true)
    expect(w.get('[data-test="person-1"]').text()).toMatch(/Ana\s*admin\s*you/)
    expect(w.get('[data-test="person-1"]').findAll('button')).toHaveLength(0)
    expect(w.get('[data-test="person-2"]').findAll('button').map((b) => b.text()))
      .toEqual(['Reset password', 'Make admin', 'Remove'])
  })

  it('adds somebody and shows them', async () => {
    const w = await open(true)
    people = [ANA, BO, { id: 3, name: 'Cy', admin: false }]
    await submit(w, 'add-person', { name: ' Cy ', password: 'a first password' })
    expect(calls).toEqual([
      { call: 'POST /api/users', body: { name: 'Cy', password: 'a first password' } },
      { call: 'GET /api/users', body: undefined },
    ])
    expect(w.find('[data-test="person-3"]').exists()).toBe(true)
    expect(w.text()).toContain('Cy can sign in now.')
  })

  it('resets a password', async () => {
    const w = await open(true)
    await click(w, '[data-test="person-2"] [data-test="reset"]')
    await submit(w, 'reset-form', { reset: 'short' })
    expect(w.text()).toContain('A password needs 10 to 200 characters.')
    await submit(w, 'reset-form', { reset: 'a first password' })
    expect(calls).toContainEqual({ call: 'PUT /api/users/2/password', body: { password: 'a first password' } })
    expect(w.find('[data-test="reset-form"]').exists()).toBe(false)
    expect(w.text()).toContain('Bo has a new password')
  })

  it.each([[false, 'Make admin'], [true, 'Remove as admin']])('when admin is %s offers "%s"', async (admin, label) => {
    people = [ANA, { ...BO, admin }]
    const w = await open(true)
    const button = '[data-test="person-2"] [data-test="admin"]'
    expect(w.get(button).text()).toBe(label)
    await click(w, button)
    expect(calls).toEqual([
      { call: 'PUT /api/users/2/admin', body: { admin: !admin } },
      { call: 'GET /api/users', body: undefined },
    ])
  })

  it('removes somebody only after a yes', async () => {
    const w = await open(true)
    const ask = vi.spyOn(window, 'confirm').mockReturnValue(false)
    await click(w, '[data-test="person-2"] [data-test="remove"]')
    expect(ask).toHaveBeenCalledWith('Remove Bo? Their ratings and statuses are deleted too.')
    expect(calls).toEqual([])
    ask.mockReturnValue(true)
    people = [ANA]
    await click(w, '[data-test="person-2"] [data-test="remove"]')
    expect(calls.map((c) => c.call)).toEqual(['DELETE /api/users/2', 'GET /api/users'])
    expect(w.find('[data-test="person-2"]').exists()).toBe(false)
  })

  it.each([
    ['name_taken', 'Somebody already has that name.'],
    ['last_admin', 'There has to be at least one admin.'],
  ])('explains %s', async (error, message) => {
    const w = await open(true)
    vi.spyOn(window, 'confirm').mockReturnValue(true)
    refusal = { status: 409, error }
    if (error === 'name_taken') await submit(w, 'add-person', { name: 'Bo', password: 'a first password' })
    else await click(w, `[data-test="person-2"] [data-test="${error === 'last_admin' ? 'admin' : 'remove'}"]`)
    expect(w.get('[role="alert"]').text()).toBe(message)
  })
})
