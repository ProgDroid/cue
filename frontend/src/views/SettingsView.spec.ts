import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { mount, flushPromises } from '@vue/test-utils'
import SettingsView from './SettingsView.vue'
import { createPinia, setActivePinia } from 'pinia'
import { useCatalogueStore } from '@/stores/catalogue'
import { useSession } from '@/stores/session'
import * as userDataApi from '@/api/userData'

// The account cards have their own tests, and would ask the server for the people.
const refreshPeople = vi.fn()
const stubs = {
  RouterLink: true,
  AccountCard: true,
  PeopleCard: { template: '<div />', methods: { refresh: refreshPeople } },
}

beforeEach(() => {
  setActivePinia(createPinia())
  useSession().admin = true
})
afterEach(() => vi.restoreAllMocks())

const status = {
  running: false,
  lastRun: { status: 'ok', itemCount: 3, finishedAt: '2026-06-22T03:00:00' },
  sources: [{ source: 'plex', lastRun: '2026-06-22T03:00:00', status: 'ok', itemCount: 3 }],
  catalogue: { titles: 3, movies: 2, series: 1, embedded: 3 },
}

describe('SettingsView', () => {
  it('renders catalogue stats from the status endpoint', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue({ ok: true, json: () => Promise.resolve(status) }))
    const wrapper = mount(SettingsView, { global: { stubs } })
    await flushPromises()
    expect(wrapper.text()).toContain('plex')
    expect(wrapper.find('[data-test="stat-titles"]').text()).toContain('3')
  })

  it('triggers a sync when the button is clicked', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce({ ok: true, json: () => Promise.resolve(status) }) // initial load
      .mockResolvedValueOnce({ status: 202, ok: true })                          // POST /api/sync
      .mockResolvedValue({ ok: true, json: () => Promise.resolve(status) })      // refresh
    vi.stubGlobal('fetch', fetchMock)
    const wrapper = mount(SettingsView, { global: { stubs } })
    await flushPromises()
    await wrapper.find('[data-test="sync-now"]').trigger('click')
    await flushPromises()
    expect(fetchMock).toHaveBeenCalledWith('/api/sync', { method: 'POST' })
  })

  it('reloads the catalogue when a sync transitions running -> done', async () => {
    const notRunningStatus = {
      running: false,
      lastRun: null,
      sources: [],
      catalogue: { titles: 0, movies: 0, series: 0, embedded: 0 },
    }
    const doneStatus = {
      running: false,
      lastRun: { status: 'ok', itemCount: 5, finishedAt: '2026-06-23T04:00:00' },
      sources: [],
      catalogue: { titles: 5, movies: 3, series: 2, embedded: 5 },
    }

    // onMounted: not running (busy=false). Click Sync → onSync sets busy=true,
    // POSTs, then calls refresh(). refresh() sees wasRunning=true, status=done
    // (running:false) → triggers load().
    let started = false
    const asked: string[] = []
    vi.stubGlobal('fetch', vi.fn(async (path: string, init?: RequestInit) => {
      asked.push(path)
      if (init?.method === 'POST') {
        started = true
        return { status: 202, ok: true }
      }
      const answer = path === '/api/sync/status' ? (started ? doneStatus : notRunningStatus)
        : { plexAvailable: true, plex: null, anilist: null }
      return { ok: true, json: () => Promise.resolve(answer) }
    }))

    const pinia = createPinia()
    setActivePinia(pinia)
    useSession().admin = true
    const loadSpy = vi.spyOn(useCatalogueStore(), 'load').mockResolvedValue()

    const wrapper = mount(SettingsView, {
      global: { plugins: [pinia], stubs },
    })
    await flushPromises() // onMounted: not running → busy=false, no reload
    expect(loadSpy).not.toHaveBeenCalled()

    await wrapper.find('[data-test="sync-now"]').trigger('click')
    await flushPromises() // onSync: busy=true → POST → refresh(wasRunning=true, done) → load()
    expect(loadSpy).toHaveBeenCalledTimes(1)
    // The sync also read everybody's Plex and AniList.
    expect(asked.filter((path) => path === '/api/connections')).toHaveLength(2)
    expect(refreshPeople).toHaveBeenCalledTimes(1)
  })

  it('imports a ratings file and re-fetches the catalogue', async () => {
    // Initial status load for onMounted.
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue({ ok: true, json: () => Promise.resolve(status) }))
    const importSpy = vi
      .spyOn(userDataApi, 'importRatings')
      .mockResolvedValue({ imported: 5, skipped: 1, matched: 3 })

    const pinia = createPinia()
    setActivePinia(pinia)
    useSession().admin = true
    // Spy on the same store instance the component will resolve (same pinia).
    const loadSpy = vi.spyOn(useCatalogueStore(), 'load').mockResolvedValue()

    const wrapper = mount(SettingsView, {
      global: { plugins: [pinia], stubs },
    })
    await flushPromises()

    const input = wrapper.find('[data-test="imdb-file"]')
    const file = new File(['Const,Your Rating\ntt1,9\n'], 'ratings.csv', { type: 'text/csv' })
    // jsdom's File lacks .text(); stub it.
    Object.defineProperty(file, 'text', { value: () => Promise.resolve('Const,Your Rating\ntt1,9\n') })
    Object.defineProperty(input.element, 'files', { value: [file], configurable: true })
    await input.trigger('change')
    await flushPromises()

    expect(importSpy).toHaveBeenCalledWith('Const,Your Rating\ntt1,9\n')
    expect(wrapper.find('[data-test="imdb-result"]').text()).toContain('Imported 5')
    expect(loadSpy).toHaveBeenCalled()
  })
})
