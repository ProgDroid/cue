import { defineStore } from 'pinia'
import { markRaw } from 'vue'
import type { ServiceKey, Title, TitleKind, ThreadStep, AskResult, WatchState, WatchStatus } from '@/types'
import { getCatalogue } from '@/api/client'
import { getForYou } from '@/api/forYou'
import { askService } from '@/services'
import { setRating as apiSetRating, clearRating as apiClearRating, setStatus as apiSetStatus } from '@/api/userData'

/** Unified best-available external rating on a 0–10 scale, or null if none. */
export function externalRating(t: Title): number | null {
  return t.score ?? t.anilistScore
}

type Status = 'idle' | 'loading' | 'ready' | 'error'
type ServiceFilter = 'all' | ServiceKey
type TypeFilter = 'all' | TitleKind
export type SeenFilter = 'all' | 'towatch' | 'watched'
export type SortKey = 'relevance' | 'trending' | 'foryou' | 'rating' | 'year' | 'az'

/** Minimum number of positively-rated/watched titles before "For you" is offered. */
const FOR_YOU_MIN_BASIS = 3

/** A title rated this or lower is never recommended, even with more to watch. */
const DISLIKED_MAX = 4

const NOT_SEEN: WatchState = { status: 'unseen', newEpisodes: false }

/** Writes in flight for one title: they reach the server in the order they were made. */
interface PendingWrites {
  latest: number
  tail: Promise<unknown>
  /** What the server last said, to fall back to. */
  saved: { state: WatchState; rating: number | null }
}

/** Monotonic id of the latest loadForYou call; responses from older calls are dropped. */
let forYouSeq = 0

/** Trending order: recently-new titles first (newest first), then best external rating, then id. */
function byTrending(a: Title, b: Title): number {
  if ((a.newSince != null) !== (b.newSince != null)) return a.newSince != null ? -1 : 1
  if (a.newSince != null && b.newSince != null && a.newSince !== b.newSince) return b.newSince - a.newSince
  const ra = externalRating(a)
  const rb = externalRating(b)
  if (ra !== rb) {
    if (ra == null) return 1
    if (rb == null) return -1
    return rb - ra
  }
  return a.id - b.id
}

interface ForYouState {
  status: Status
  ids: number[]
  basis: number
}

interface State {
  catalogue: Title[]
  status: Status
  error: string | null
  query: string
  service: ServiceFilter
  type: TypeFilter
  genre: 'all' | string
  sort: SortKey
  /** The sort to restore when an answer is cleared. */
  browseSort: SortKey
  forYou: ForYouState
  minRating: number
  seen: SeenFilter
  /** Titles missing here are Not seen. */
  states: Record<number, WatchState>
  ratings: Record<number, number>
  answerActive: boolean
  resultIds: number[]
  line: string
  sub: string
  thread: ThreadStep[]
  resolving: boolean
  askError: string | null
  userDataError: string | null
  pendingWrites: Map<number, PendingWrites>
  /** Changes made so far: lets load() notice one made while it was reading. */
  writesMade: number
}

export const useCatalogueStore = defineStore('catalogue', {
  state: (): State => ({
    catalogue: [],
    status: 'idle',
    error: null,
    query: '',
    service: 'all',
    type: 'all',
    genre: 'all',
    sort: 'trending',
    browseSort: 'trending',
    forYou: { status: 'idle', ids: [], basis: 0 },
    minRating: 0,
    seen: 'all',
    states: {},
    ratings: {},
    answerActive: false,
    resultIds: [],
    line: '',
    sub: '',
    thread: [],
    resolving: false,
    askError: null,
    userDataError: null,
    pendingWrites: markRaw(new Map()),
    writesMade: 0,
  }),

  getters: {
    /**
     * For you can be selected. `basis` is the last good (ready) basis: 0 until the
     * first ready response, and kept across reloads and failed reloads.
     */
    forYouAvailable: (state): boolean => state.forYou.basis >= FOR_YOU_MIN_BASIS,
    /** A ready response says the basis is too small: show the unlock hint. */
    forYouLocked: (state): boolean =>
      state.forYou.status === 'ready' && state.forYou.basis < FOR_YOU_MIN_BASIS,
    stateOf: (state) => (id: number): WatchState => state.states[id] ?? NOT_SEEN,
    /** There is something left to watch. */
    isToWatch() {
      return (id: number): boolean => {
        const s = this.stateOf(id)
        return s.status !== 'watched' || s.newEpisodes
      }
    },
    ratingOf: (state) => (id: number): number | null => state.ratings[id] ?? null,
    similar() {
      return (id: number): Title[] => {
        const self = this.catalogue.find((t: Title) => t.id === id)
        if (!self) return []
        const selfGenres = new Set(self.genres)
        return (this.catalogue as Title[])
          .filter((t: Title) => t.id !== id && t.genres.some((g: string) => selfGenres.has(g)))
          .map((t: Title) => ({ t, shared: t.genres.filter((g: string) => selfGenres.has(g)).length }))
          .sort((a, b) => b.shared - a.shared || (b.t.score ?? -Infinity) - (a.t.score ?? -Infinity))
          .slice(0, 5)
          .map((x) => x.t)
      }
    },

    genres(state): string[] {
      const set = new Set<string>()
      for (const t of state.catalogue) for (const g of t.genres) set.add(g)
      return [...set].sort()
    },

    visibleTitles(state): Title[] {
      const base = state.answerActive
        ? state.resultIds.map(id => state.catalogue.find(t => t.id === id)).filter((t): t is Title => !!t)
        : state.catalogue.slice()
      let out = base
      const q = state.query.trim().toLowerCase()
      if (q) out = out.filter(t => t.title.toLowerCase().includes(q))
      if (state.service !== 'all') out = out.filter(t => t.services.includes(state.service as ServiceKey))
      if (state.type !== 'all') out = out.filter(t => t.type === state.type)
      if (state.genre !== 'all') out = out.filter(t => t.genres.includes(state.genre))
      if (state.minRating > 0)
        out = out.filter(t => {
          const r = externalRating(t)
          return r != null && r >= state.minRating
        })
      // A watched show with new episodes is in both.
      if (state.seen === 'towatch') out = out.filter(t => this.isToWatch(t.id))
      if (state.seen === 'watched') out = out.filter(t => this.stateOf(t.id).status === 'watched')

      const byRating = (a: Title, b: Title) =>
        (externalRating(b) ?? -Infinity) - (externalRating(a) ?? -Infinity)
      switch (state.sort) {
        case 'az': out.sort((a, b) => a.title.localeCompare(b.title)); break
        case 'year': out.sort((a, b) => b.year - a.year); break
        case 'rating': out.sort(byRating); break
        case 'trending': out.sort(byTrending); break
        case 'foryou': {
          const rank = new Map<number, number>()
          if (state.forYou.status === 'ready') state.forYou.ids.forEach((id, i) => rank.set(id, i))
          const isRanked = (t: Title) =>
            rank.has(t.id) && this.isToWatch(t.id) && !(state.ratings[t.id] <= DISLIKED_MAX)
          const ranked = out.filter(isRanked).sort((a, b) => (rank.get(a.id) ?? 0) - (rank.get(b.id) ?? 0))
          const rest = out.filter(t => !isRanked(t)).sort(byTrending)
          out = ranked.concat(rest)
          break
        }
        case 'relevance': /* keep base order */ break
      }
      return out
    },
  },

  actions: {
    setQuery(v: string) { this.query = v },
    setService(v: ServiceFilter) { this.service = v },
    setType(v: TypeFilter) { this.type = v },
    setGenre(v: 'all' | string) { this.genre = v },
    setSort(v: SortKey) { this.sort = v },
    setMinRating(n: number) { this.minRating = n },
    setSeen(v: SeenFilter) { this.seen = v },

    showSaved(id: number, saved: PendingWrites['saved']) {
      this.states[id] = saved.state
      if (saved.rating == null) delete this.ratings[id]
      else this.ratings[id] = saved.rating
    },

    /**
     * Send one change to a title, already shown on screen. The server's answer (or, if it
     * failed, what was saved before) is shown only when no newer change was made meanwhile.
     */
    async write(id: number, send: () => Promise<WatchState & { rating?: number | null }>, failed: string) {
      this.userDataError = null
      const w = this.pendingWrites.get(id)!
      const seq = ++w.latest
      this.writesMade++
      const sent = w.tail.then(send)
      w.tail = sent.catch(() => undefined)
      try {
        const r = await sent
        w.saved = {
          state: { status: r.status, newEpisodes: r.newEpisodes },
          rating: r.rating === undefined ? w.saved.rating : r.rating,
        }
        void this.loadForYou()
      } catch (e) {
        this.userDataError = e instanceof Error ? e.message : failed
      }
      if (seq === w.latest) {
        this.showSaved(id, w.saved)
        this.pendingWrites.delete(id)
      }
    },

    /** Remember what is on screen before the first of a run of changes to a title. */
    beginWrite(id: number) {
      if (this.pendingWrites.has(id)) return
      const saved = { state: this.stateOf(id), rating: this.ratingOf(id) }
      this.pendingWrites.set(id, { latest: 0, tail: Promise.resolve(), saved })
    },

    /**
     * Choosing Watched again is a new choice: it clears the new-episodes mark, and covers
     * an episode watched today that the server has not noticed yet.
     */
    async setStatus(id: number, status: WatchStatus) {
      if (status !== 'watched' && this.stateOf(id).status === status) return
      this.beginWrite(id)
      this.states[id] = { status, newEpisodes: false }
      await this.write(id, () => apiSetStatus(id, status), 'Could not update the status.')
    },

    async setRating(id: number, n: number) {
      this.beginWrite(id)
      this.ratings[id] = n
      await this.write(id, () => apiSetRating(id, n), 'Could not save rating.')
    },

    async clearRating(id: number) {
      this.beginWrite(id)
      delete this.ratings[id]
      await this.write(id, () => apiClearRating(id), 'Could not clear rating.')
    },

    async load() {
      this.status = 'loading'
      this.error = null
      try {
        // A list read before a change was saved would undo that change on screen.
        let catalogue: Title[]
        let writes: number
        do {
          while (this.pendingWrites.size > 0)
            await Promise.all([...this.pendingWrites.values()].map(w => w.tail))
          writes = this.writesMade
          catalogue = await getCatalogue()
        } while (writes !== this.writesMade)
        this.catalogue = markRaw(catalogue)
        const states: Record<number, WatchState> = {}
        const ratings: Record<number, number> = {}
        for (const t of this.catalogue) {
          if (t.status !== 'unseen') states[t.id] = { status: t.status, newEpisodes: t.newEpisodes }
          if (t.rating != null) ratings[t.id] = t.rating
        }
        this.states = states
        this.ratings = ratings
        this.status = 'ready'
      } catch (e) {
        this.error = e instanceof Error ? e.message : 'Failed to load catalogue'
        this.status = 'error'
        return
      }
      void this.loadForYou()
    },

    /** Fetch the For-you ranking. Never throws; a newer call supersedes older in-flight ones. */
    async loadForYou() {
      const seq = ++forYouSeq
      if (this.forYou.status !== 'ready') this.forYou.status = 'loading'
      try {
        const r = await getForYou()
        if (seq !== forYouSeq) return
        this.forYou = { status: 'ready', ids: r.ids, basis: r.basis }
        if (this.sort === 'foryou' && r.basis < FOR_YOU_MIN_BASIS)
          this.sort = this.browseSort === 'foryou' ? 'trending' : this.browseSort
      } catch {
        if (seq !== forYouSeq) return
        this.forYou.status = 'error' // keep the previous ids
      }
    },

    enterAnswer() {
      if (!this.answerActive) {
        this.browseSort = this.sort
        this.sort = 'relevance'
      }
      this.answerActive = true
    },

    applyResult(label: string, r: AskResult) {
      this.enterAnswer()
      this.resultIds = r.ids
      this.line = r.line
      this.sub = r.sub
      this.thread.push({ label, line: r.line, sub: r.sub, ids: r.ids })
    },

    async submitAsk(q: string) {
      this.askError = null
      this.resolving = true
      try {
        this.applyResult(q, await askService.ask(q, this.catalogue))
      } catch (e) {
        this.askError = e instanceof Error ? e.message : 'Ask is unavailable right now.'
        this.enterAnswer()
      } finally {
        this.resolving = false
      }
    },

    async refine(kind: 'lighter' | 'shorter' | 'surprise') {
      const current = this.resultIds
        .map(id => this.catalogue.find(t => t.id === id))
        .filter((t): t is Title => t != null)
      this.askError = null
      this.resolving = true
      try {
        this.applyResult(`↻ ${kind}`, await askService.refine(kind, current))
      } catch (e) {
        this.askError = e instanceof Error ? e.message : 'Ask is unavailable right now.'
        this.enterAnswer()
      } finally {
        this.resolving = false
      }
    },

    async moreLike(title: Title) {
      this.askError = null
      this.resolving = true
      try {
        this.applyResult(`≈ ${title.title}`, await askService.similar(title, this.catalogue))
      } catch (e) {
        this.askError = e instanceof Error ? e.message : 'Ask is unavailable right now.'
        this.enterAnswer()
      } finally {
        this.resolving = false
      }
    },

    stepThread(i: number) {
      const step = this.thread[i]; if (!step) return
      this.thread = this.thread.slice(0, i + 1)
      this.resultIds = step.ids; this.line = step.line; this.sub = step.sub; this.answerActive = true
    },

    clearThread() {
      if (this.answerActive) this.sort = this.browseSort
      this.answerActive = false; this.resultIds = []; this.line = ''; this.sub = ''; this.thread = []; this.askError = null
    },
  },
})
