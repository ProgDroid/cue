import type { Link } from './connections'
import { apiError, apiFetch } from './http'

export interface Person {
  id: number
  name: string
  admin: boolean
  plex?: Link | null
  anilist?: Link | null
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

/** Everybody with an account. All of this is for admins; the server refuses the rest. */
export async function getPeople(): Promise<Person[]> {
  return (await (await send('GET', '/api/users')).json()) as Person[]
}

export async function addPerson(name: string, password: string): Promise<void> {
  await send('POST', '/api/users', { name, password })
}

/** Give somebody a password they have to replace, and sign them out everywhere. */
export async function resetPassword(id: number, password: string): Promise<void> {
  await send('PUT', `/api/users/${id}/password`, { password })
}

export async function setAdmin(id: number, admin: boolean): Promise<void> {
  await send('PUT', `/api/users/${id}/admin`, { admin })
}

export async function removePerson(id: number): Promise<void> {
  await send('DELETE', `/api/users/${id}`)
}
