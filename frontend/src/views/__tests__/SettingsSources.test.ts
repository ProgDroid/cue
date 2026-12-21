import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { flushPromises, mount } from '@vue/test-utils'
import { setActivePinia, createPinia } from 'pinia'
import SettingsView from '../SettingsView.vue'
import { explain } from '@/api/http'
import { useSession } from '@/stores/session'

vi.mock('@/page', async (original) => ({
  ...(await original<typeof import('@/page')>()),
  reloadPage: vi.fn(),
}))

const STATUS = {
  running: false, lastRun: null, sources: [], motn: null,
  catalogue: { titles: 1, movies: 1, series: 0, embedded: 1 },
}
/** 21 December, 04:01 where the reader is. */
const READ_AT = new Date(2026, 11, 21, 4, 1).getTime() / 1000
const link = (label: string, error: string | null = null) => ({ label, readAt: READ_AT, error })
const PROFILES = [
  { id: '101', name: 'Ana', pin: true, main: true, takenBy: 1 },
  { id: '102', name: 'Bo (tv)', pin: false, main: false, takenBy: null },
  { id: '103', name: 'Cy', pin: true, main: false, takenBy: null },
  { id: '104', name: 'Kids', pin: false, main: false, takenBy: null },
]

let calls: { call: string; body: unknown }[]
let own: Record<string, unknown>
let people: Record<string, unknown>[]
/** Answers to what changes something, by "METHOD path". */
let answers: Record<string, [number, unknown]>

async function open(admin: boolean) {
  useSession().$patch({ state: 'in', name: admin ? 'Ana' : 'Bo', admin })
  const w = mount(SettingsView, { global: { stubs: { RouterLink: true } } })
  await flushPromises()
  calls = []
  return w
}
type Page = Awaited<ReturnType<typeof open>>

async function click(w: Page, selector: string) {
  await w.get(selector).trigger('click')
  await flushPromises()
}
async function submit(w: Page, form: string) {
  await w.get(`[data-test="${form}"]`).trigger('submit')
  await flushPromises()
}
/** What was sent to change something. */
const sent = () => calls.filter((c) => !c.call.startsWith('GET'))
const asked = (path: string) => calls.filter((c) => c.call === `GET ${path}`).length

beforeEach(() => {
  setActivePinia(createPinia())
  calls = []
  own = { plexAvailable: true, plex: link('Ana'), anilist: null }
  people = [
    { id: 1, name: 'Ana', admin: true, plex: link('Ana'), anilist: null },
    { id: 2, name: 'Bo', admin: false, plex: null, anilist: null },
  ]
  answers = {}
  vi.stubGlobal('fetch', vi.fn(async (path: string, init?: RequestInit) => {
    const call = `${init?.method ?? 'GET'} ${path}`
    calls.push({ call, body: init?.body ? JSON.parse(init.body as string) : undefined })
    const ok = (body: unknown) => new Response(JSON.stringify(body))
    if (call in answers) {
      const [status, body] = answers[call]
      return new Response(status === 204 ? null : JSON.stringify(body), { status })
    }
    if (path === '/api/sync/status') return ok(STATUS)
    if (path === '/api/connections') return ok(own)
    if (path === '/api/users') return ok(people)
    if (path === '/api/plex/profiles') return ok(PROFILES)
    if (path === '/api/catalogue') return ok([])
    throw new Error(`unexpected ${call}`)
  }))
  vi.spyOn(window, 'confirm').mockReturnValue(true)
})
afterEach(() => {
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe('Plex in the people list', () => {
  it('shows what everybody has, one\'s own row included', async () => {
    const w = await open(true)
    expect(w.get('[data-test="plex-1"]').text()).toContain('Plex: Ana · last read 21 Dec, 04:01')
    expect(w.get('[data-test="plex-1"]').findAll('button').map((b) => b.text()))
      .toEqual(['Change', 'Read again', 'Disconnect'])
    expect(w.get('[data-test="plex-2"]').text()).toContain('Plex: not connected')
    expect(w.get('[data-test="plex-2"]').findAll('button').map((b) => b.text())).toEqual(['Connect'])
    expect(w.find('[data-test="plex-form"]').exists()).toBe(false)
  })

  it('offers the profiles, and says why one cannot be picked', async () => {
    const w = await open(true)
    await click(w, '[data-test="plex-2"] [data-test="plex-choose"]')
    expect(asked('/api/plex/profiles')).toBe(1)
    const options = w.get('[data-test="plex-2"] select').findAll('option').slice(1)
    expect(options.map((o) => [o.text(), o.attributes('disabled') !== undefined])).toEqual([
      ['Ana (Ana has it)', true],
      ['Bo (tv)', false],
      ['Cy (has a PIN)', true],
      ['Kids', false],
    ])
  })

  it('lets the owner of the main profile keep it, PIN or not', async () => {
    const w = await open(true)
    await click(w, '[data-test="plex-1"] [data-test="plex-choose"]')
    const select = w.get('[data-test="plex-1"] select')
    expect((select.element as HTMLSelectElement).value).toBe('101')
    expect(select.findAll('option')[1].attributes('disabled')).toBeUndefined()
  })

  it.each([
    [{ films: 1, shows: 2 }, 'Read from Plex: 1 film and 2 shows played.'],
    [{ films: 0, shows: 0 }, 'Nothing has been played on this profile. Is it the right one?'],
  ])('connects somebody and says what came: %j', async (came, words) => {
    const w = await open(true)
    answers['PUT /api/users/2/plex'] = [200, came]
    await click(w, '[data-test="plex-2"] [data-test="plex-choose"]')
    await w.get('[data-test="plex-2"] select').setValue('102')
    people[1].plex = link('Bo (tv)')
    await submit(w, 'plex-form')
    expect(window.confirm).not.toHaveBeenCalled()
    expect(sent()).toEqual([{ call: 'PUT /api/users/2/plex', body: { profile: '102' } }])
    const row = w.get('[data-test="plex-2"]').text()
    expect(row).toContain(words)
    expect(row).toContain('Plex: Bo (tv)')
    expect(w.find('[data-test="plex-form"]').exists()).toBe(false)
    expect(asked('/api/catalogue')).toBe(0)
  })

  it('says it is reading, and takes no second press meanwhile', async () => {
    const w = await open(true)
    let finish = (_: Response) => {}
    vi.mocked(fetch).mockImplementationOnce(() => new Promise((done) => { finish = done }))
    await click(w, '[data-test="plex-1"] [data-test="plex-again"]')
    expect(w.get('[data-test="plex-1"] [role="status"]').text()).toBe('Reading from Plex…')
    for (const b of w.get('[data-test="plex-1"]').findAll('button')) {
      expect(b.attributes('disabled')).toBeDefined()
    }
    finish(new Response(JSON.stringify({ films: 1, shows: 0 })))
    await flushPromises()
    expect(w.get('[data-test="plex-1"]').text()).toContain('1 film and 0 shows played')
  })

  it('reads again without asking, and shows one\'s own new statuses', async () => {
    const w = await open(true)
    answers['PUT /api/users/1/plex'] = [200, { films: 3, shows: 1 }]
    await click(w, '[data-test="plex-1"] [data-test="plex-again"]')
    expect(window.confirm).not.toHaveBeenCalled()
    expect(sent()).toEqual([{ call: 'PUT /api/users/1/plex', body: { profile: null } }])
    expect(asked('/api/catalogue')).toBe(1)
    expect(asked('/api/connections')).toBe(1)
    expect(asked('/api/session')).toBe(1)
  })

  it('asks before a change that removes something, and not for the same profile', async () => {
    const w = await open(true)
    answers['PUT /api/users/1/plex'] = [200, { films: 3, shows: 1 }]
    vi.mocked(window.confirm).mockReturnValue(false)
    await click(w, '[data-test="plex-1"] [data-test="plex-choose"]')
    await w.get('[data-test="plex-1"] select').setValue('104')
    await submit(w, 'plex-form')
    expect(window.confirm).toHaveBeenCalledWith('This removes what Plex added for Ana. '
      + 'Ratings and statuses set in cue stay. Films no longer on Plex cannot be read again.')
    expect(sent()).toEqual([])
    await w.get('[data-test="plex-1"] select').setValue('101')
    await submit(w, 'plex-form')
    expect(window.confirm).toHaveBeenCalledTimes(1)
    expect(sent()).toEqual([{ call: 'PUT /api/users/1/plex', body: { profile: '101' } }])
  })

  it('asks as well when somebody else has connected them since this page was opened', async () => {
    const w = await open(true)
    vi.mocked(window.confirm).mockReturnValue(false)
    answers['GET /api/plex/profiles'] = [200, PROFILES.map((p) => (p.id === '104' ? { ...p, takenBy: 2 } : p))]
    await click(w, '[data-test="plex-2"] [data-test="plex-choose"]')
    await w.get('[data-test="plex-2"] select').setValue('102')
    await submit(w, 'plex-form')
    expect(window.confirm).toHaveBeenCalledTimes(1)
    expect(sent()).toEqual([])
  })

  it('does not threaten to remove anything when a lost profile is chosen again', async () => {
    people[0].plex = link('unknown profile', 'profile_lost')
    const w = await open(true)
    answers['PUT /api/users/1/plex'] = [200, { films: 3, shows: 1 }]
    expect(w.get('[data-test="plex-problem"]').text()).toContain('nothing is lost')
    await click(w, '[data-test="plex-1"] [data-test="plex-choose"]')
    await w.get('[data-test="plex-1"] select').setValue('104')
    await submit(w, 'plex-form')
    expect(window.confirm).not.toHaveBeenCalled()
    expect(sent()).toHaveLength(1)
  })

  it('names whose Plex each button is about', async () => {
    const w = await open(true)
    const names = (n: number) =>
      w.get(`[data-test="plex-${n}"]`).findAll('button').map((b) => b.attributes('aria-label'))
    expect(names(1)).toEqual(['Change: Plex for Ana', 'Read again: Plex for Ana', 'Disconnect: Plex for Ana'])
    expect(names(2)).toEqual(['Connect: Plex for Bo'])
  })

  it('disconnects after a yes only', async () => {
    const w = await open(true)
    answers['DELETE /api/users/1/plex'] = [204, null]
    vi.mocked(window.confirm).mockReturnValue(false)
    await click(w, '[data-test="plex-1"] [data-test="plex-leave"]')
    expect(sent()).toEqual([])
    vi.mocked(window.confirm).mockReturnValue(true)
    people[0].plex = null
    await click(w, '[data-test="plex-1"] [data-test="plex-leave"]')
    expect(sent()).toEqual([{ call: 'DELETE /api/users/1/plex', body: undefined }])
    expect(w.get('[data-test="plex-1"]').text()).toContain('Disconnected from Plex.')
    expect(w.get('[data-test="plex-1"]').text()).toContain('Plex: not connected')
  })

  it('explains a refusal and keeps the form', async () => {
    const w = await open(true)
    answers['PUT /api/users/2/plex'] = [409, { error: 'open_server' }]
    await click(w, '[data-test="plex-2"] [data-test="plex-choose"]')
    await w.get('[data-test="plex-2"] select').setValue('102')
    await submit(w, 'plex-form')
    expect(w.get('[data-test="plex-2"] [role="alert"]').text()).toContain('lets anybody on the network in')
    expect(w.find('[data-test="plex-form"]').exists()).toBe(true)
  })

  it('drops what came in before once a night has failed', async () => {
    const w = await open(true)
    answers['PUT /api/users/1/plex'] = [200, { films: 3, shows: 1 }]
    await click(w, '[data-test="plex-1"] [data-test="plex-again"]')
    expect(w.get('[data-test="plex-1"]').text()).toContain('3 films')
    people[0].plex = link('Ana', 'plex_tv')
    await w.findComponent({ name: 'PeopleCard' }).vm.refresh()
    await flushPromises()
    expect(w.get('[data-test="plex-1"]').text()).toContain('plex.tv did not answer')
    expect(w.get('[data-test="plex-1"]').text()).not.toContain('3 films')
  })

  it('shows what somebody else has changed meanwhile', async () => {
    const w = await open(true)
    answers['PUT /api/users/1/plex'] = [409, { error: 'changed_meanwhile' }]
    people[0].plex = null
    await click(w, '[data-test="plex-1"] [data-test="plex-again"]')
    expect(w.get('[data-test="plex-1"] [role="alert"]').text()).toContain('changed somewhere else')
    expect(w.get('[data-test="plex-1"]').text()).toContain('Plex: not connected')
  })

  it('shows a failed night, without the name of an AniList list', async () => {
    people[0].plex = link('Ana', 'token_refused')
    people[1].anilist = { readAt: READ_AT, error: 'no_such_list' }
    const w = await open(true)
    expect(w.get('[data-test="plex-1"] [data-test="plex-problem"]').text()).toContain('PLEX_TOKEN')
    expect(w.get('[data-test="anilist-2"]').text()).toContain('could not be read last time')
    expect(w.find('[data-test="anilist-1"]').exists()).toBe(false)
  })

  it('says nothing about a list that was read, and when a profile was not read yet', async () => {
    people[0].plex = { label: 'Ana', readAt: null, error: null }
    people[1].anilist = { readAt: READ_AT, error: null }
    const w = await open(true)
    expect(w.get('[data-test="plex-1"]').text()).toContain('Plex: Ana · not read yet')
    expect(w.find('[data-test="anilist-2"]').exists()).toBe(false)
  })

  it('without a Plex says nothing, except to somebody who still has one', async () => {
    own = { plexAvailable: false, plex: null, anilist: null }
    people[0].plex = null
    people[1].plex = link('Bo (tv)')
    const w = await open(true)
    expect(w.find('[data-test="plex-1"]').exists()).toBe(false)
    expect(w.get('[data-test="plex-2"]').findAll('button').map((b) => b.text())).toEqual(['Disconnect'])
    expect(w.find('[data-test="own-plex"]').exists()).toBe(false)
  })
})

describe('one\'s own account', () => {
  it('sets an AniList name and shows what came', async () => {
    own = { plexAvailable: true, plex: null, anilist: null }
    const w = await open(false)
    expect(w.get('[data-test="own-plex"]').text()).toContain('An admin can choose your profile.')
    answers['PUT /api/connections/anilist'] = [200, { titles: 120, scores: 1 }]
    await w.get('input[name="anilist"]').setValue(' bobs-list ')
    own.anilist = link('bobs-list')
    await submit(w, 'anilist-form')
    expect(window.confirm).not.toHaveBeenCalled()
    expect(sent()).toEqual([{ call: 'PUT /api/connections/anilist', body: { name: 'bobs-list' } }])
    const text = w.get('[data-test="own-sources"]').text()
    expect(text).toContain('Read from AniList: 120 titles, 1 score.')
    expect(text).toContain('Connected · last read 21 Dec, 04:01.')
    expect(asked('/api/catalogue')).toBe(1)
  })

  it('asks before another name, not before the same one', async () => {
    own.anilist = link('ana', 'empty_list')
    const w = await open(false)
    answers['PUT /api/connections/anilist'] = [200, { titles: 0, scores: 0 }]
    expect((w.get('input[name="anilist"]').element as HTMLInputElement).value).toBe('ana')
    expect(w.get('[data-test="anilist-problem"]').text()).toContain('press Save')
    vi.mocked(window.confirm).mockReturnValue(false)
    await w.get('input[name="anilist"]').setValue('anna')
    await submit(w, 'anilist-form')
    expect(window.confirm).toHaveBeenCalledWith(
      'This removes what AniList added for you. Ratings and statuses set in cue stay.')
    expect(sent()).toEqual([])
    await w.get('input[name="anilist"]').setValue('ana')
    await submit(w, 'anilist-form')
    expect(sent()).toHaveLength(1)
  })

  it.each([
    ['anilist-leave', 'DELETE /api/connections/anilist', 'Disconnected from AniList.'],
    ['own-plex-leave', 'DELETE /api/connections/plex', 'Disconnected from Plex.'],
  ])('%s leaves after a yes only', async (button, call, words) => {
    own.anilist = link('ana')
    const w = await open(true)
    answers[call] = [204, null]
    vi.mocked(window.confirm).mockReturnValue(false)
    await click(w, `[data-test="${button}"]`)
    expect(sent()).toEqual([])
    vi.mocked(window.confirm).mockReturnValue(true)
    await click(w, `[data-test="${button}"]`)
    expect(sent().map((c) => c.call)).toEqual([call])
    expect(w.get('[data-test="own-sources"]').text()).toContain(words)
    // The people list shows the same.
    expect(asked('/api/users')).toBe(1)
  })

  it('says what happened beside what it happened to', async () => {
    own.anilist = link('ana')
    const w = await open(true)
    const heard = (words: string) => {
      const text = w.get('[data-test="own-sources"]').text()
      return [text.indexOf(words), text.indexOf('Plex: Ana')]
    }
    answers['PUT /api/connections/anilist'] = [200, { titles: 2, scores: 1 }]
    await submit(w, 'anilist-form')
    const [came, plex] = heard('Read from AniList')
    expect(came).toBeGreaterThan(-1)
    expect(plex).toBeGreaterThan(came)
    expect(w.findAll('[data-test="own-sources"] [role="status"]')).toHaveLength(1)
    answers['DELETE /api/connections/plex'] = [500, {}]
    await click(w, '[data-test="own-plex-leave"]')
    expect(w.findAll('[data-test="own-sources"] [role="alert"]')).toHaveLength(1)
    expect(w.find('[data-test="own-plex"] ~ [role="alert"]').exists()).toBe(true)
  })

  it('shows what was changed somewhere else meanwhile', async () => {
    own.anilist = link('ana')
    const w = await open(false)
    answers['PUT /api/connections/anilist'] = [409, { error: 'changed_meanwhile' }]
    own.anilist = null
    await submit(w, 'anilist-form')
    expect(w.get('[data-test="own-sources"] [role="alert"]').text()).toContain('changed somewhere else')
    expect(w.find('[data-test="anilist-leave"]').exists()).toBe(false)
  })

  it('explains a refusal and keeps what was typed', async () => {
    const w = await open(false)
    answers['PUT /api/connections/anilist'] = [409, { error: 'no_such_list' }]
    await w.get('input[name="anilist"]').setValue('nobody')
    await submit(w, 'anilist-form')
    expect(w.get('[data-test="own-sources"] [role="alert"]').text()).toContain('no public list by that name')
    expect((w.get('input[name="anilist"]').element as HTMLInputElement).value).toBe('nobody')
  })

  it.each([
    [true, 'library_missing', 'press Read again.'],
    [false, 'library_missing', 'ask an admin to press Read again.'],
    [true, 'profile_gone', 'Choose another one'],
    [false, 'profile_gone', 'Ask an admin to choose another one'],
    [false, 'profile_lost', 'Ask an admin to choose the profile again'],
    [false, 'wrong_person', 'Ask an admin to connect it again.'],
  ])(
    'tells an admin (%s) what to do about %s', async (admin, code, words) => {
      own.plex = link('Bo (tv)', code)
      const w = await open(admin)
      expect(w.get('[data-test="own-plex-problem"]').text()).toContain(words)
    })
})

describe('words', () => {
  it('promises another try at night only for what is connected', async () => {
    own = { plexAvailable: false, plex: null, anilist: null }
    const w = await open(false)
    answers['PUT /api/connections/anilist'] = [409, { error: 'anilist_down' }]
    await w.get('input[name="anilist"]').setValue('ana')
    await submit(w, 'anilist-form')
    expect(w.get('[data-test="own-sources"] [role="alert"]').text())
      .toBe('AniList did not answer, so nothing has changed. Try again later.')
    for (const code of ['plex_tv', 'plex_server', 'anilist_down', 'id_map_down', 'not_stored', 'too_slow']) {
      expect(explain(code)).toMatch(/ cue tries again every night[.]$/)
      expect(explain(code)).not.toContain('Try again later')
    }
  })

  it('has some for every code the server uses, and for one it does not know', async () => {
    const fallback = explain('something_new')
    expect(fallback).toBe('The last read failed. cue tries again every night.')
    const { readFileSync } = await vi.importActual<{ readFileSync: (path: string, as: 'utf8') => string }>('node:fs')
    const codes = (file: string, from: string, pattern: RegExp) =>
      [...readFileSync(`../src/${file}`, 'utf8').split(from)[1].matchAll(pattern)].map((m) => m[1])
    const problems = codes('db/connections.rs', 'impl Problem {', /Self::\w+ => "([a-z_]+)"/g)
    const refusals = codes('routes/connections.rs', 'fn ', /conflict\("([a-z_]+)"\)/g)
    expect(problems).toContain('too_slow')
    expect(refusals).toContain('profile_taken')
    for (const code of [...problems, ...refusals]) expect(explain(code), code).not.toBe(fallback)
  })
})
