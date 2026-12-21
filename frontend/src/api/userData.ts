import type { WatchState, WatchStatus } from '@/types'
import { apiFetch } from './http'

/** What a title looks like after a rating was written: a rating can change its status. */
export type RatedState = WatchState & { rating: number | null }

function errMsg(status: number): string {
  if (status === 422) return 'No IMDb match — can\'t save for this title.'
  return `Request failed (HTTP ${status})`
}

export async function setRating(id: number, rating: number): Promise<RatedState> {
  const res = await apiFetch(`/api/titles/${id}/rating`, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ rating }),
  })
  if (!res.ok) throw new Error(errMsg(res.status))
  return (await res.json()) as RatedState
}

export async function clearRating(id: number): Promise<RatedState> {
  const res = await apiFetch(`/api/titles/${id}/rating`, { method: 'DELETE' })
  if (!res.ok) throw new Error(errMsg(res.status))
  return (await res.json()) as RatedState
}

export async function setStatus(id: number, status: WatchStatus): Promise<WatchState> {
  const res = await apiFetch(`/api/titles/${id}/status`, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ status }),
  })
  if (!res.ok) throw new Error(errMsg(res.status))
  return (await res.json()) as WatchState
}

export async function importRatings(
  csv: string,
): Promise<{ imported: number; skipped: number; matched: number }> {
  const res = await apiFetch('/api/import/ratings', {
    method: 'POST',
    headers: { 'Content-Type': 'text/csv' },
    body: csv,
  })
  if (!res.ok) throw new Error(errMsg(res.status))
  return (await res.json()) as { imported: number; skipped: number; matched: number }
}
