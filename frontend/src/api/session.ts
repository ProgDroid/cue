import { apiError, apiFetch } from './http'

/** Where this browser stands with the server. */
export type Session =
  | { state: 'in' | 'mustChange'; id: number; name: string; admin: boolean; attention: boolean }
  | { state: 'setup' | 'signedOut' }

const json = (method: string, body: unknown): RequestInit => ({
  method,
  headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify(body),
})

/** Plain `fetch`: a 401 here is an answer, not the end of a session. */
export async function getSession(): Promise<Session> {
  const res = await fetch('/api/session')
  const body = (await res.json()) as Record<string, unknown>
  if (res.status === 401) return { state: body.setupNeeded === true ? 'setup' : 'signedOut' }
  if (!res.ok || typeof body.name !== 'string' || typeof body.id !== 'number') throw await apiError(res)
  return {
    state: body.mustChange === true ? 'mustChange' : 'in',
    id: body.id,
    name: body.name,
    admin: body.admin === true,
    // Their Plex or AniList has not been read for days.
    attention: body.attention === true,
  }
}

/** Make the first account; the browser is then signed in. */
export async function setUp(name: string, password: string): Promise<void> {
  const res = await fetch('/api/setup', json('POST', { name, password }))
  if (!res.ok) throw await apiError(res)
}

export async function signIn(name: string, password: string): Promise<void> {
  const res = await fetch('/api/session', json('POST', { name, password }))
  if (!res.ok) throw await apiError(res)
}

/** Sign out on this device, or on all of them. */
export async function signOut(everywhere = false): Promise<void> {
  const res = await apiFetch(everywhere ? '/api/sessions' : '/api/session', { method: 'DELETE' })
  if (!res.ok) throw await apiError(res)
}

/** Change one's own password. The other devices are signed out. */
export async function changePassword(current: string, next: string): Promise<void> {
  const res = await apiFetch('/api/password', json('PUT', { current, new: next }))
  if (!res.ok) throw await apiError(res)
}
