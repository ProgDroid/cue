import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useSession } from '../session'

let attention: boolean

beforeEach(() => {
  setActivePinia(createPinia())
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({
    id: 1, name: 'Ana', admin: true, mustChangePassword: false, attention,
  }))))
})
afterEach(() => vi.unstubAllGlobals())

describe('attention', () => {
  it.each([true, false])('is known from the start: %s', async (now) => {
    attention = now
    const session = useSession()
    await session.load()
    expect(session.state).toBe('in')
    expect(session.attention).toBe(now)
  })

  it('goes away once the source works again, without a reload', async () => {
    attention = true
    const session = useSession()
    await session.load()
    attention = false
    await session.check()
    expect(session.attention).toBe(false)
  })
})
