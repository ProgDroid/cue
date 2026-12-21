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
  not_found: 'That account no longer exists.',
  admin_only: 'Only an admin can do that.',
  token_refused: "The server's Plex token (PLEX_TOKEN) no longer works. Whoever runs the server has to set a new one.",
  plex_tv: 'plex.tv did not answer, so nothing has changed.',
  plex_server: 'The Plex server did not answer, so nothing has changed.',
  open_server: 'The Plex server lets anybody on the network in without signing in, so cue cannot tell profiles apart. '
    + 'In Plex, under Settings > Network, empty the list of addresses allowed without auth.',
  wrong_person: 'The answer was about somebody else, so nothing was stored. Check the name or profile, and connect it again.',
  profile_gone: 'That profile is no longer in the Plex Home. Choose another one, or disconnect.',
  has_pin: 'That profile has a PIN, which cue cannot use yet.',
  not_shared: 'That profile has no access to the Plex server. Share the libraries with it in Plex.',
  no_libraries: 'That profile sees no film or show library on the Plex server.',
  library_missing: 'A Plex library that was there before is missing, so cue kept what it had. If that is right, press Read again.',
  anilist_down: 'AniList did not answer, so nothing has changed.',
  id_map_down: 'The list that matches anime to titles could not be fetched, so nothing has changed.',
  no_such_list: 'AniList has no public list by that name. Check the name, and that the profile is not private.',
  empty_list: 'The AniList list is empty now, so cue kept what it had. If that is right, press Save.',
  no_scores: 'The AniList list has no scores any more, so cue kept what it had. If that is right, press Save.',
  too_slow: 'Reading took too long, so nothing has changed.',
  not_stored: 'What was read could not be saved. The server\'s log says more.',
  profile_lost: 'The server\'s Plex token was replaced before cue knew whose profile this was. '
    + 'Choose the profile again; nothing is lost.',
  switch_refused: 'Plex does not let cue switch to that profile. '
    + 'The server\'s Plex token (PLEX_TOKEN) has to belong to the owner of the Plex Home.',
  profile_taken: 'Another account has that profile.',
  changed_meanwhile: 'This was changed somewhere else meanwhile, so nothing was saved. This is how it is now.',
  not_connected: 'There is nothing to read again. Choose a profile first.',
  plex_not_set_up: 'Plex is not set up on this server.',
}

/** What may work the next time without anybody doing anything. */
const PASSING = new Set(['plex_tv', 'plex_server', 'anilist_down', 'id_map_down', 'too_slow', 'not_stored'])

/** What only an admin can do about Plex, and what to say to others. */
const FOR_ADMINS = [
  ['press Read again', 'ask an admin to press Read again'],
  ['Choose another one', 'Ask an admin to choose another one'],
  ['Choose the profile again', 'Ask an admin to choose the profile again'],
  ['Check the name or profile, and connect it again', 'Ask an admin to connect it again'],
]

/** Why the last nightly read of something connected failed. */
export function explain(code: string, admin = true): string {
  const text = MESSAGES[code] ?? 'The last read failed.'
  const full = PASSING.has(code) || !(code in MESSAGES) ? `${text} cue tries again every night.` : text
  return admin ? full : FOR_ADMINS.reduce((t, [mine, theirs]) => t.replace(mine, theirs), full)
}

/** A refusal from the server: `code` for the program, `message` for the person. */
export class ApiError extends Error {
  readonly code: string

  constructor(code: string, message: string) {
    super(message)
    this.code = code
  }
}

let account: number | null = null

/** Say whose page this is; `apiFetch` tells the server with every call. */
export function actFor(id: number | null): void {
  account = id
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
  // Nothing is connected by what failed, so nothing is tried again at night.
  const later = PASSING.has(code) ? ' Try again later.' : ''
  return new ApiError(code, code in MESSAGES ? MESSAGES[code] + later : `Request failed (HTTP ${res.status})`)
}

/**
 * `fetch` for everything behind the sign-in. When the server says the session is over, or
 * that a new password is due, the page starts over and shows what is needed.
 */
export async function apiFetch(input: string, init?: RequestInit): Promise<Response> {
  // Tabs share the sign-in. If somebody else has signed in from another one, the server
  // sees that this page is not theirs and answers 401.
  const asked = account === null ? init
    : { ...init, headers: { ...(init?.headers as Record<string, string>), 'X-Cue-Account': String(account) } }
  const res = asked === undefined ? await fetch(input) : await fetch(input, asked)
  if (res.status === 401
    || (res.status === 403 && (await bodyOf(res)).error === 'password_change_required')) {
    useSession().ended()
  }
  return res
}
