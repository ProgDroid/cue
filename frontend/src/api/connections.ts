import { apiError, apiFetch } from './http'

/** What feeds a person from outside, and how the last read went. */
export interface Link {
  /** The profile or list. Left out where it is nobody else's business. */
  label?: string
  /** Unix seconds; null before the first read. */
  readAt: number | null
  /** Why the last read failed: a code that `explain` puts into words. */
  error: string | null
}

export interface Connections {
  /** Whether this server has a Plex at all. */
  plexAvailable: boolean
  plex: Link | null
  anilist: Link | null
}

export interface Profile {
  id: string
  name: string
  pin: boolean
  main: boolean
  /** The account that has it. */
  takenBy: number | null
}

async function send(method: string, path: string, body?: unknown): Promise<Response> {
  const res = await apiFetch(path, body === undefined ? { method } : {
    method,
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  })
  if (!res.ok) throw await apiError(res)
  return res
}

/** One's own. */
export async function getConnections(): Promise<Connections> {
  return (await (await send('GET', '/api/connections')).json()) as Connections
}

/** Follow a list, or read it again. */
export async function setAniList(name: string): Promise<{ titles: number; scores: number }> {
  return (await send('PUT', '/api/connections/anilist', { name })).json()
}

/** Stop being fed, and drop what came from there. */
export async function leave(source: 'plex' | 'anilist'): Promise<void> {
  await send('DELETE', `/api/connections/${source}`)
}

/** The rest is for admins; the server refuses it to others. */
export async function getProfiles(): Promise<Profile[]> {
  return (await (await send('GET', '/api/plex/profiles')).json()) as Profile[]
}

/** Give somebody a Plex profile; null reads the one they have again. */
export async function connectPlex(user: number, profile: string | null): Promise<{ films: number; shows: number }> {
  return (await send('PUT', `/api/users/${user}/plex`, { profile })).json()
}

export async function disconnectPlex(user: number): Promise<void> {
  await send('DELETE', `/api/users/${user}/plex`)
}
