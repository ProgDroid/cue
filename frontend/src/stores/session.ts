import { ref } from 'vue'
import { defineStore } from 'pinia'
import { getSession, type Session } from '@/api/session'
import { reloadPage } from '@/page'

export type SessionState = Session['state'] | 'loading' | 'error'

/** Who is using cue, and what the page may show them. */
export const useSession = defineStore('session', () => {
  const state = ref<SessionState>('loading')
  const name = ref('')
  const admin = ref(false)
  let ending = false

  async function load(): Promise<void> {
    state.value = 'loading'
    try {
      const s = await getSession()
      if ('name' in s) {
        name.value = s.name
        admin.value = s.admin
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

  return { state, name, admin, load, ended }
})
