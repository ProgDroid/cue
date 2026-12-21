import { useSession } from '@/stores/session'

/** What the server's `error` codes about accounts mean, in words. */
const MESSAGES: Record<string, string> = {
  wrong_login: 'Wrong name or password',
  wrong_password: 'That is not your current password.',
  same_password: 'Choose a password that differs from the current one.',
  invalid_name: 'A name needs 1 to 40 characters.',
  invalid_password: 'A password needs 10 to 200 characters.',
  already_set_up: 'The first account has already been created. Sign in instead.',
  name_taken: 'Somebody already has that name.',
  last_admin: 'There has to be at least one admin.',
  feeds_account: "This account receives the server's Plex and AniList data, so it can't be removed yet.",
  not_found: 'That account no longer exists.',
  admin_only: 'Only an admin can do that.',
}

/** A refusal from the server: `code` for the program, `message` for the person. */
export class ApiError extends Error {
  readonly code: string

  constructor(code: string, message: string) {
    super(message)
    this.code = code
  }
}

async function bodyOf(res: Response): Promise<Record<string, unknown>> {
  try {
    const body: unknown = await res.clone().json()
    return typeof body === 'object' && body !== null ? (body as Record<string, unknown>) : {}
  } catch {
    return {}
  }
}

/** Turn an answer that is not ok into an error worth showing. */
export async function apiError(res: Response): Promise<ApiError> {
  const { error, retryAfter } = await bodyOf(res)
  const code = typeof error === 'string' ? error : ''
  if (code === 'slow_down') {
    const s = typeof retryAfter === 'number' ? retryAfter : 60
    return new ApiError(code, `Too many tries. Wait ${s} second${s === 1 ? '' : 's'}, then try again.`)
  }
  return new ApiError(code, MESSAGES[code] ?? `Request failed (HTTP ${res.status})`)
}

/**
 * `fetch` for everything behind the sign-in. When the server says the session is over, or
 * that a new password is due, the page starts over and shows what is needed.
 */
export async function apiFetch(input: string, init?: RequestInit): Promise<Response> {
  const res = init === undefined ? await fetch(input) : await fetch(input, init)
  if (res.status === 401
    || (res.status === 403 && (await bodyOf(res)).error === 'password_change_required')) {
    useSession().ended()
  }
  return res
}
