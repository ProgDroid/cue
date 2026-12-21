import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { setActivePinia, createPinia } from 'pinia'
import App from '@/App.vue'
import AppHeader from '@/components/AppHeader.vue'
import { isUnencrypted, reloadPage } from '@/page'

vi.mock('@/page', async (original) => ({
  ...(await original<typeof import('@/page')>()),
  reloadPage: vi.fn(),
  isUnencrypted: vi.fn(() => false),
}))

type Answer = [status: number, body: unknown]
const SETUP: Answer = [401, { error: 'signed_out', setupNeeded: true }]
const SIGNED_OUT: Answer = [401, { error: 'signed_out', setupNeeded: false }]
const ANA: Answer = [200, { id: 1, name: 'ána', admin: true, mustChange: false }]
const MUST_CHANGE: Answer = [200, { id: 2, name: 'Bo', admin: false, mustChange: true }]

/** Answers by "METHOD path", the last one repeating. Records what was sent. */
let sent: { call: string; body: unknown }[]
function server(answers: Record<string, Answer[]>): void {
  sent = []
  vi.stubGlobal('fetch', vi.fn(async (path: string, init?: RequestInit) => {
    const call = `${init?.method ?? 'GET'} ${path}`
    sent.push({ call, body: init?.body ? JSON.parse(init.body as string) : undefined })
    const queue = answers[call]
    if (!queue) throw new Error(`unexpected ${call}`)
    const [status, body] = queue.length > 1 ? queue.shift()! : queue[0]
    return new Response(JSON.stringify(body), { status })
  }))
}

async function open() {
  const w = mount(App, {
    global: { stubs: { RouterView: { template: '<div data-test="app" />' } }, mocks: { $router: { push: vi.fn() } } },
  })
  await flushPromises()
  return w
}
type Page = Awaited<ReturnType<typeof open>>

async function fill(w: Page, fields: Record<string, string>) {
  for (const [name, value] of Object.entries(fields)) await w.get(`input[name="${name}"]`).setValue(value)
  await w.get('form').trigger('submit')
  await flushPromises()
}
const alert = (w: Page) => w.get('[role="alert"]').text()

beforeEach(() => {
  setActivePinia(createPinia())
  vi.mocked(reloadPage).mockClear()
  vi.mocked(isUnencrypted).mockReturnValue(false)
})
afterEach(() => vi.unstubAllGlobals())
// App listens to the document, so one left mounted would answer in the next test.
enableAutoUnmount(afterEach)

describe('what each state shows', () => {
  it.each([
    [SETUP, 'Create your account', ['username', 'new-password', 'new-password']],
    [SIGNED_OUT, 'Sign in', ['username', 'current-password']],
    [MUST_CHANGE, 'Choose a new password', ['username', 'current-password', 'new-password', 'new-password']],
  ])('%j', async (session, title, autocomplete) => {
    server({ 'GET /api/session': [session] })
    const w = await open()
    expect(w.get('h1').text()).toBe(title)
    expect(w.findAll('input').map((i) => i.attributes('autocomplete'))).toEqual(autocomplete)
    expect(w.find('[data-test="app"]').exists()).toBe(false)
    expect(w.findComponent(AppHeader).exists()).toBe(false)
    expect(sent.map((s) => s.call)).toEqual(['GET /api/session'])
  })

  it('the app, for somebody signed in, with their initial', async () => {
    server({ 'GET /api/session': [ANA] })
    const w = await open()
    expect(w.find('[data-test="app"]').exists()).toBe(true)
    expect(w.find('form').exists()).toBe(false)
    expect(w.get('.avatar').text()).toBe('Á')
    expect(w.get('.avatar').attributes('aria-label')).toBe('Open settings: ána')
  })

  it('nothing at all until the server has answered', async () => {
    vi.stubGlobal('fetch', vi.fn(() => new Promise(() => {})))
    const w = await open()
    expect(w.text()).toBe('')
  })

  it.each([
    ['an error', () => Promise.resolve(new Response('', { status: 500 }))],
    ['a broken body', () => Promise.resolve(new Response('<html>', { status: 200 }))],
    ['no network', () => Promise.reject(new TypeError('failed'))],
  ])('Retry after %s, never a sign-in form', async (_, reply) => {
    vi.stubGlobal('fetch', vi.fn(reply))
    const w = await open()
    expect(w.find('form').exists()).toBe(false)
    server({ 'GET /api/session': [ANA] })
    await w.get('[data-test="retry"]').trigger('click')
    await flushPromises()
    expect(w.find('[data-test="app"]').exists()).toBe(true)
  })

  it.each([true, false])('the warning when unencrypted is %s', async (unencrypted) => {
    vi.mocked(isUnencrypted).mockReturnValue(unencrypted)
    server({ 'GET /api/session': [SIGNED_OUT] })
    const w = await open()
    expect(w.find('[data-test="unencrypted"]').exists()).toBe(unencrypted)
  })
})

describe('signing in', () => {
  it('sends the name and password, then starts the page over', async () => {
    server({ 'GET /api/session': [SIGNED_OUT, ANA], 'POST /api/session': [ANA] })
    const w = await open()
    await fill(w, { username: 'Ana', password: 'x' })
    expect(sent[1]).toEqual({ call: 'POST /api/session', body: { name: 'Ana', password: 'x' } })
    expect(reloadPage).toHaveBeenCalledTimes(1)
  })

  it.each([
    [[401, { error: 'wrong_login' }] as Answer, 'Wrong name or password'],
    [[429, { error: 'slow_down', retryAfter: 4 }] as Answer, 'Too many tries. Wait 4 seconds, then try again.'],
    [[500, null] as Answer, 'Request failed (HTTP 500)'],
  ])('explains %j and keeps the name', async (reply, message) => {
    server({ 'GET /api/session': [SIGNED_OUT], 'POST /api/session': [reply] })
    const w = await open()
    await fill(w, { username: 'Ana', password: 'a long password' })
    expect(alert(w)).toBe(message)
    expect((w.get('input[name="username"]').element as HTMLInputElement).value).toBe('Ana')
    expect(w.get('button').attributes('disabled')).toBeUndefined()
    expect(reloadPage).not.toHaveBeenCalled()
  })

  it('says so when the browser drops the cookie, instead of asking again for no reason', async () => {
    server({ 'GET /api/session': [SIGNED_OUT], 'POST /api/session': [ANA] })
    const w = await open()
    await fill(w, { username: 'Ana', password: 'a long password' })
    expect(alert(w)).toContain('Your browser did not keep the sign-in.')
    expect(reloadPage).not.toHaveBeenCalled()
  })
})

describe('choosing a password', () => {
  it('creates the first account', async () => {
    server({ 'GET /api/session': [SETUP, ANA], 'POST /api/setup': [ANA] })
    const w = await open()
    await fill(w, { username: 'Ana', password: 'a long password', again: 'a long password' })
    expect(sent[1]).toEqual({ call: 'POST /api/setup', body: { name: 'Ana', password: 'a long password' } })
    expect(reloadPage).toHaveBeenCalledTimes(1)
  })

  it.each([
    ['short', 'short', 'A password needs 10 to 200 characters.'],
    ['a long password', 'a long passwort', 'The two passwords are not the same.'],
  ])('refuses %s / %s without asking the server', async (password, again, message) => {
    server({ 'GET /api/session': [SETUP] })
    const w = await open()
    await fill(w, { username: 'Ana', password, again })
    expect(alert(w)).toBe(message)
    expect((w.get('input[name="username"]').element as HTMLInputElement).value).toBe('Ana')
    expect(sent).toHaveLength(1)
  })

  it('becomes the sign-in page when somebody else was first, and says why', async () => {
    server({
      'GET /api/session': [SETUP, SIGNED_OUT],
      'POST /api/setup': [[409, { error: 'already_set_up' }]],
    })
    const w = await open()
    await fill(w, { username: 'Ana', password: 'a long password', again: 'a long password' })
    expect(w.get('h1').text()).toBe('Sign in')
    expect(alert(w)).toContain('already been created')
  })

  it('can be put off by signing out', async () => {
    server({ 'GET /api/session': [MUST_CHANGE], 'DELETE /api/session': [[200, null]] })
    const w = await open()
    await w.get('[data-test="sign-out"]').trigger('click')
    await flushPromises()
    expect(sent.at(-1)!.call).toBe('DELETE /api/session')
    expect(reloadPage).toHaveBeenCalledTimes(1)
  })

  it('replaces a password somebody else chose', async () => {
    server({ 'GET /api/session': [MUST_CHANGE], 'PUT /api/password': [[403, { error: 'wrong_password' }], ANA] })
    const w = await open()
    const fields = { current: 'the first one', password: 'my own password', again: 'my own password' }
    await fill(w, fields)
    expect(alert(w)).toBe('That is not your current password.')
    expect(reloadPage).not.toHaveBeenCalled()
    await fill(w, fields)
    expect(sent.at(-1)).toEqual({
      call: 'PUT /api/password', body: { current: 'the first one', new: 'my own password' },
    })
    expect(reloadPage).toHaveBeenCalledTimes(1)
  })
})

describe('coming back to a tab', () => {
  const BO: Answer = [200, { id: 2, name: 'Bo', admin: false, mustChange: false }]
  const look = async () => {
    document.dispatchEvent(new Event('visibilitychange'))
    await flushPromises()
  }

  it.each([
    ['somebody else has signed in', ANA, BO, 1],
    ['the session has ended', ANA, SIGNED_OUT, 1],
    ['somebody has signed in', SIGNED_OUT, ANA, 1],
    ['nothing has changed', ANA, ANA, 0],
    ['nobody has signed in yet', SIGNED_OUT, SIGNED_OUT, 0],
    ['the server does not answer', ANA, [500, null] as Answer, 0],
  ])('when %s', async (_, then, now, reloads) => {
    server({ 'GET /api/session': [then, now] })
    await open()
    await look()
    expect(reloadPage).toHaveBeenCalledTimes(reloads)
  })

  it('also when the browser brings back a page from its history', async () => {
    server({ 'GET /api/session': [ANA, BO] })
    await open()
    const show = (persisted: boolean) => window.dispatchEvent(Object.assign(new Event('pageshow'), { persisted }))
    show(false)
    await flushPromises()
    expect(sent).toHaveLength(1)
    show(true)
    await flushPromises()
    expect(reloadPage).toHaveBeenCalledTimes(1)
  })
})

describe('isUnencrypted', () => {
  it('is about plain http from another computer', async () => {
    const real = (await vi.importActual<typeof import('@/page')>('@/page')).isUnencrypted
    expect(real({ protocol: 'http:', hostname: 'cue.example' })).toBe(true)
    expect(real({ protocol: 'https:', hostname: 'cue.example' })).toBe(false)
    expect(real({ protocol: 'http:', hostname: 'localhost' })).toBe(false)
  })
})
