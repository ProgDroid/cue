import { describe, it, expect, beforeEach, vi } from 'vitest'
import { setActivePinia, createPinia } from 'pinia'
import { useCatalogueStore } from '@/stores/catalogue'
import type { Title, WatchState } from '@/types'

vi.mock('@/api/forYou', () => ({ getForYou: vi.fn().mockResolvedValue({ ids: [], basis: 0 }) }))
vi.mock('@/api/userData', () => ({
  setRating: vi.fn(),
  clearRating: vi.fn(),
  setStatus: vi.fn(),
}))
vi.mock('@/api/client', () => ({ getCatalogue: vi.fn() }))
import { setRating, clearRating, setStatus } from '@/api/userData'
import { getCatalogue } from '@/api/client'

const watched: WatchState = { status: 'watched', newEpisodes: false }
const returning: WatchState = { status: 'watched', newEpisodes: true }
const inProgress: WatchState = { status: 'in_progress', newEpisodes: false }
const unseen: WatchState = { status: 'unseen', newEpisodes: false }

function deferred<T>() {
  let resolve!: (v: T) => void
  let reject!: (e: unknown) => void
  const promise = new Promise<T>((res, rej) => { resolve = res; reject = rej })
  return { promise, resolve, reject }
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
})

describe('catalogue store: watch status', () => {
  it('shows the choice at once and then what the server says', async () => {
    const answer = deferred<WatchState>()
    vi.mocked(setStatus).mockReturnValue(answer.promise)
    const store = useCatalogueStore()
    const done = store.setStatus(5, 'in_progress')
    expect(store.stateOf(5)).toEqual(inProgress)
    answer.resolve(watched)
    await done
    expect(setStatus).toHaveBeenCalledWith(5, 'in_progress')
    expect(store.stateOf(5)).toEqual(watched)
    expect(store.userDataError).toBeNull()
  })

  it('goes back to what was saved when the server refuses', async () => {
    vi.mocked(setStatus).mockRejectedValue(new Error('boom'))
    const store = useCatalogueStore()
    store.states[5] = returning
    await store.setStatus(5, 'unseen')
    expect(store.stateOf(5)).toEqual(returning)
    expect(store.userDataError).toBe('boom')
  })

  it('sends quick clicks in order, and an early answer does not undo a later click', async () => {
    const first = deferred<WatchState>()
    vi.mocked(setStatus).mockReturnValueOnce(first.promise).mockResolvedValueOnce(watched)
    const store = useCatalogueStore()
    const a = store.setStatus(5, 'in_progress')
    const b = store.setStatus(5, 'watched')
    await Promise.resolve()
    expect(setStatus).toHaveBeenCalledTimes(1)
    first.resolve(inProgress)
    await a
    expect(store.stateOf(5)).toEqual(watched)
    await b
    expect(vi.mocked(setStatus).mock.calls).toEqual([[5, 'in_progress'], [5, 'watched']])
    expect(store.stateOf(5)).toEqual(watched)
  })

  it('a later click that fails falls back to the earlier one that was saved', async () => {
    vi.mocked(setStatus).mockResolvedValueOnce(inProgress).mockRejectedValueOnce(new Error('x'))
    const store = useCatalogueStore()
    const a = store.setStatus(5, 'in_progress')
    const b = store.setStatus(5, 'watched')
    await Promise.all([a, b])
    expect(store.stateOf(5)).toEqual(inProgress)
  })

  it('pressing Watched again is sent again; the other two are not', async () => {
    vi.mocked(setStatus).mockResolvedValue(watched)
    const store = useCatalogueStore()
    store.states[5] = returning
    await store.setStatus(5, 'watched')
    expect(setStatus).toHaveBeenCalledTimes(1)
    expect(store.stateOf(5)).toEqual(watched)
    await store.setStatus(5, 'watched')
    expect(setStatus).toHaveBeenCalledTimes(2)
    store.states[5] = inProgress
    await store.setStatus(5, 'in_progress')
    expect(setStatus).toHaveBeenCalledTimes(2)
  })

  it('filters by what is left to watch', () => {
    const store = useCatalogueStore()
    const t = (id: number) => ({ id, title: String(id), services: [], genres: [] }) as unknown as Title
    store.catalogue = [t(1), t(2), t(3), t(4)]
    store.states = { 2: inProgress, 3: watched, 4: returning }
    const shown = () => store.visibleTitles.map((x) => x.id)
    expect(shown()).toEqual([1, 2, 3, 4])
    store.setSeen('towatch')
    expect(shown()).toEqual([1, 2, 4])
    store.setSeen('watched')
    expect(shown()).toEqual([3, 4])
  })
})

describe('catalogue store: a change made while the list is loading', () => {
  const item = (state: WatchState, rating: number | null) =>
    ({ id: 5, title: 'x', services: [], genres: [], rating, ...state }) as unknown as Title

  it('survives a list that was read before it was saved', async () => {
    const old = deferred<Title[]>()
    vi.mocked(getCatalogue).mockReturnValueOnce(old.promise).mockResolvedValueOnce([item(watched, 9)])
    vi.mocked(setStatus).mockResolvedValue(watched)
    const store = useCatalogueStore()
    const loading = store.load()
    await store.setStatus(5, 'watched')
    old.resolve([item(unseen, 9)])
    await loading
    expect(store.stateOf(5)).toEqual(watched)
    expect(store.ratingOf(5)).toBe(9)
  })

  it.each([
    ['saved', () => Promise.resolve(inProgress), inProgress],
    ['refused', () => Promise.reject(new Error('x')), watched],
  ] as const)('keeps the rating from the list when the change is %s later', async (_, answer, end) => {
    const go = deferred<void>()
    vi.mocked(setStatus).mockImplementation(() => go.promise.then(answer))
    vi.mocked(getCatalogue).mockResolvedValueOnce([item(watched, 9)]).mockResolvedValueOnce([item(end, 9)])
    const store = useCatalogueStore()
    const loading = store.load()
    const writing = store.setStatus(5, 'in_progress')
    await new Promise((r) => setTimeout(r))
    go.resolve()
    await Promise.all([loading, writing])
    expect(store.stateOf(5)).toEqual(end)
    expect(store.ratingOf(5)).toBe(9)
  })
})

describe('catalogue store: ratings', () => {
  it('a rating brings the status the server worked out', async () => {
    vi.mocked(setRating).mockResolvedValue({ rating: 8, ...watched })
    const store = useCatalogueStore()
    await store.setRating(5, 8)
    expect(store.ratingOf(5)).toBe(8)
    expect(store.stateOf(5)).toEqual(watched)
  })

  it('setRating optimistically sets and rolls back on failure', async () => {
    vi.mocked(setRating).mockRejectedValue(new Error('nope'))
    const store = useCatalogueStore()
    store.ratings[5] = 3
    const done = store.setRating(5, 8)
    expect(store.ratingOf(5)).toBe(8)
    await done
    expect(store.ratingOf(5)).toBe(3)
    expect(store.userDataError).toBe('nope')
  })

  it('clearRating removes the rating on success', async () => {
    vi.mocked(clearRating).mockResolvedValue({ rating: null, ...unseen })
    const store = useCatalogueStore()
    store.ratings[5] = 9
    await store.clearRating(5)
    expect(store.ratingOf(5)).toBeNull()
    expect(clearRating).toHaveBeenCalledWith(5)
  })

  it('clearRating rolls back and records error on failure', async () => {
    vi.mocked(clearRating).mockRejectedValue(new Error('fail'))
    const store = useCatalogueStore()
    store.ratings[5] = 9
    await store.clearRating(5)
    expect(store.ratingOf(5)).toBe(9)
    expect(store.userDataError).toBe('fail')
  })

  it('a failed first rating leaves the title unrated', async () => {
    vi.mocked(setRating).mockRejectedValue(new Error('x'))
    const store = useCatalogueStore()
    await store.setRating(7, 8)
    expect(store.ratingOf(7)).toBeNull()
    expect(store.userDataError).toBe('x')
  })

  it('a rating survives a status change made straight after it', async () => {
    vi.mocked(setRating).mockResolvedValue({ rating: 8, ...watched })
    vi.mocked(setStatus).mockResolvedValue(inProgress)
    const store = useCatalogueStore()
    await Promise.all([store.setRating(5, 8), store.setStatus(5, 'in_progress')])
    expect(store.ratingOf(5)).toBe(8)
    expect(store.stateOf(5)).toEqual(inProgress)
  })
})
