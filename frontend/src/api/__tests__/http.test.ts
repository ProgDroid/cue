import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { setActivePinia, createPinia } from 'pinia'
import { reloadPage } from '@/page'
import { getCatalogue } from '../client'
import { actFor, apiError, apiFetch } from '../http'

vi.mock('@/page', async (original) => ({
  ...(await original<typeof import('@/page')>()),
  reloadPage: vi.fn(),
}))

const answer = (status: number, body: unknown) =>
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify(body), { status })))

beforeEach(() => {
  setActivePinia(createPinia())
  vi.mocked(reloadPage).mockClear()
})
afterEach(() => {
  actFor(null)
  vi.unstubAllGlobals()
})

describe('apiFetch', () => {
  it('says whose page is asking, so that a tab left open cannot act for the next person', async () => {
    answer(200, {})
    await apiFetch('/api/sync', { method: 'POST' })
    expect(fetch).toHaveBeenLastCalledWith('/api/sync', { method: 'POST' })
    actFor(2)
    await apiFetch('/api/catalogue')
    expect(fetch).toHaveBeenLastCalledWith('/api/catalogue', { headers: { 'X-Cue-Account': '2' } })
    await apiFetch('/api/import/ratings', { method: 'POST', headers: { 'Content-Type': 'text/csv' }, body: 'x' })
    expect(fetch).toHaveBeenLastCalledWith('/api/import/ratings', {
      method: 'POST', headers: { 'Content-Type': 'text/csv', 'X-Cue-Account': '2' }, body: 'x',
    })
  })

  it('starts the page over once, however many calls find the session ended', async () => {
    answer(401, { error: 'signed_out', setupNeeded: false })
    const calls = await Promise.allSettled(Array.from({ length: 10 }, () => getCatalogue()))
    expect(calls.every((c) => c.status === 'rejected')).toBe(true)
    expect(reloadPage).toHaveBeenCalledTimes(1)
  })

  it('starts over when a new password is due', async () => {
    answer(403, { error: 'password_change_required' })
    await apiFetch('/api/catalogue')
    expect(reloadPage).toHaveBeenCalledTimes(1)
  })

  it.each([
    [200, {}],
    [403, { error: 'admin_only' }],
    [403, { error: 'wrong_password' }],
    [429, { error: 'slow_down', retryAfter: 2 }],
    [500, null],
  ])('leaves the page alone on %i %j, and the body readable', async (status, body) => {
    answer(status, body)
    const res = await apiFetch('/api/catalogue')
    expect(reloadPage).not.toHaveBeenCalled()
    expect(await res.json()).toEqual(body)
  })
})

describe('apiError', () => {
  it.each([
    [{ error: 'wrong_login' }, 'Wrong name or password'],
    [{ error: 'slow_down', retryAfter: 1 }, 'Too many tries. Wait 1 second, then try again.'],
    [{ error: 'slow_down', retryAfter: 8 }, 'Too many tries. Wait 8 seconds, then try again.'],
    [{ error: 'something_new' }, 'Request failed (HTTP 400)'],
    [null, 'Request failed (HTTP 400)'],
  ])('says %j as "%s"', async (body, message) => {
    const e = await apiError(new Response(JSON.stringify(body), { status: 400 }))
    expect(e.message).toBe(message)
  })

  it('copes with an answer that is not JSON', async () => {
    const e = await apiError(new Response('<html>', { status: 502 }))
    expect(e.message).toBe('Request failed (HTTP 502)')
  })
})

describe('the source', () => {
  it('calls the server through apiFetch only', () => {
    const files = import.meta.glob<string>('/src/**/*.{ts,vue}', {
      query: '?raw', import: 'default', eager: true,
    })
    const bare = Object.entries(files)
      .filter(([path]) => !/__tests__|\.(test|spec)\.ts$/.test(path))
      .filter(([, text]) => /(?<![\w.])fetch\(/.test(text))
      .map(([path]) => path)
    expect(bare.sort()).toEqual(['/src/api/http.ts', '/src/api/session.ts'])
  })
})
