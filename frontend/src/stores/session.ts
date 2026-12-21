import { ref } from 'vue'
import { defineStore } from 'pinia'
import { actFor } from '@/api/http'
import { getSession, type Session } from '@/api/session'
import { reloadPage } from '@/page'

export type SessionState = Session['state'] | 'loading' | 'error'

/** Who is using cue, and what the page may show them. */
export const useSession = defineStore('session', () => {
  const state = ref<SessionState>('loading')
  const name = ref('')
  const admin = ref(false)
  /** Their Plex or AniList has been failing for days: point at Settings. */
  const attention = ref(false)
  let id: number | null = null
  let ending = false

  async function load(): Promise<void> {
    state.value = 'loading'
    try {
      const s = await getSession()
      id = 'id' in s ? s.id : null
      actFor(id)
      if ('name' in s) {
        name.value = s.name
        admin.value = s.admin
        attention.value = s.attention
      }
      state.value = s.state
    } catch {
      // Not knowing is not the same as being signed out: offer to try again.
      state.value = 'error'
    }
  }

  /** The server no longer accepts this session. Many calls may notice; reload once. */
  function ended(): void {
    if (ending) return
    ending = true
    reloadPage()
  }

  /** Back at this tab: start over if somebody signed in or out in the meantime. */
  async function check(): Promise<void> {
    if (state.value === 'loading' || state.value === 'error') return
    let now: Session
    try {
      now = await getSession()
    } catch {
      return // The next call will tell.
    }
    if (now.state !== state.value || ('id' in now ? now.id : null) !== id) ended()
    else if ('attention' in now) attention.value = now.attention
  }

  return { state, name, admin, attention, load, check, ended }
})
