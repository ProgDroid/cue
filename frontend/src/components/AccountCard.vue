<template>
  <section class="acct" aria-labelledby="account-title">
    <h2 id="account-title">Your account: {{ session.name }}</h2>
    <form data-test="change-password" @submit.prevent="save">
      <input type="text" name="username" autocomplete="username" :value="session.name" hidden readonly />
      <label>
        Current password
        <input v-model="current" name="current" type="password" autocomplete="current-password" required />
      </label>
      <label>
        New password (at least 10 characters)
        <input v-model="password" name="password" type="password" autocomplete="new-password" required />
      </label>
      <label>
        The same password again
        <input v-model="again" name="again" type="password" autocomplete="new-password" required />
      </label>
      <div class="acct__actions"><button type="submit" :disabled="busy">Change password</button></div>
    </form>
    <hr />
    <template v-if="links">
      <OwnSources :links="links" :admin="session.admin" @changed="emit('changed')" />
      <hr />
    </template>
    <div class="acct__actions">
      <button type="button" data-test="sign-out" :disabled="busy" @click="leave(false)">Sign out</button>
      <button type="button" data-test="sign-out-everywhere" :disabled="busy" @click="leave(true)">
        Sign out everywhere
      </button>
    </div>
    <p v-if="done" class="acct__done" role="status">{{ done }}</p>
    <p v-if="error" class="acct__error" role="alert">{{ error }}</p>
  </section>
</template>

<script setup lang="ts">
import { ref } from 'vue'
import { changePassword, signOut } from '@/api/session'
import { reloadPage } from '@/page'
import { passwordProblem } from '@/passwords'
import { useSession } from '@/stores/session'
import type { Connections } from '@/api/connections'
import OwnSources from './OwnSources.vue'

defineProps<{ links: Connections | null }>()
/** One's own Plex or AniList came or went. */
const emit = defineEmits<{ changed: [] }>()

const session = useSession()
const current = ref('')
const password = ref('')
const again = ref('')
const busy = ref(false)
const done = ref('')
const error = ref('')

async function attempt(work: () => Promise<void>): Promise<void> {
  done.value = ''
  error.value = ''
  busy.value = true
  try {
    await work()
  } catch (e) {
    error.value = e instanceof Error ? e.message : 'Something went wrong.'
  } finally {
    busy.value = false
  }
}

async function save(): Promise<void> {
  if (busy.value) return
  await attempt(async () => {
    const problem = passwordProblem(password.value, again.value)
    if (problem) throw new Error(problem)
    await changePassword(current.value, password.value)
    current.value = password.value = again.value = ''
    done.value = 'Password changed. Your other devices are signed out.'
  })
}

async function leave(everywhere: boolean): Promise<void> {
  await attempt(async () => {
    await signOut(everywhere)
    reloadPage()
  })
}
</script>

<style src="../design/account-cards.css"></style>
