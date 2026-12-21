<template>
  <main class="gate" :aria-busy="session.state === 'loading'">
    <div v-if="session.state !== 'loading'" class="gate__card">
      <p class="gate__wordmark" aria-hidden="true">cue<span></span></p>

      <template v-if="session.state === 'error'">
        <h1>cue can't be reached</h1>
        <p class="gate__text">The server didn't answer. You are not signed out.</p>
        <button type="button" class="gate__button" data-test="retry" @click="session.load()">Retry</button>
      </template>

      <form v-else :key="session.state" :data-test="`form-${session.state}`" @submit.prevent="submit">
        <h1>{{ page.title }}</h1>
        <p v-if="page.text" class="gate__text">{{ page.text }}</p>

        <label v-if="session.state !== 'mustChange'">
          Name
          <input v-model="name" name="username" type="text" autocomplete="username" maxlength="40"
            spellcheck="false" required />
        </label>
        <template v-else>
          <!-- So that a password manager updates the right entry. -->
          <input type="text" name="username" autocomplete="username" :value="session.name" hidden readonly />
          <label>
            Current password
            <input v-model="current" name="current" type="password" autocomplete="current-password" required />
          </label>
        </template>

        <label>
          {{ session.state === 'mustChange' ? 'New password' : 'Password' }}
          <input v-model="password" name="password" type="password"
            :autocomplete="choosing ? 'new-password' : 'current-password'"
            :aria-describedby="choosing ? 'gate-hint' : undefined" required />
        </label>
        <template v-if="choosing">
          <p id="gate-hint" class="gate__hint">At least 10 characters.</p>
          <label>
            The same password again
            <input v-model="again" name="again" type="password" autocomplete="new-password" required />
          </label>
        </template>

        <p v-if="unencrypted" class="gate__warning" data-test="unencrypted">
          This connection is not encrypted. Others on the network could read your password.
        </p>
        <p v-if="error" class="gate__error" role="alert">{{ error }}</p>
        <button type="submit" class="gate__button" :disabled="busy">{{ busy ? 'One moment…' : page.button }}</button>
        <button v-if="session.state === 'mustChange'" type="button" class="gate__quiet" data-test="sign-out"
          :disabled="busy" @click="leave">Sign out</button>
      </form>
    </div>
  </main>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue'
import { ApiError } from '@/api/http'
import { changePassword, getSession, setUp, signIn, signOut } from '@/api/session'
import { isUnencrypted, reloadPage } from '@/page'
import { passwordProblem } from '@/passwords'
import { useSession } from '@/stores/session'

const session = useSession()
const name = ref('')
const current = ref('')
const password = ref('')
const again = ref('')
const error = ref('')
const busy = ref(false)
const unencrypted = isUnencrypted()

const choosing = computed(() => session.state !== 'signedOut')

const page = computed(() => {
  if (session.state === 'setup') {
    return {
      title: 'Create your account',
      text: 'This is the first account. It owns the ratings and statuses already here, and can add other people.',
      button: 'Create account',
    }
  }
  if (session.state === 'mustChange') {
    return {
      title: 'Choose a new password',
      text: 'Somebody else chose your current one. Pick one that only you know.',
      button: 'Save password',
    }
  }
  return { title: 'Sign in', text: '', button: 'Sign in' }
})

async function leave(): Promise<void> {
  busy.value = true
  try {
    await signOut()
    reloadPage()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : "The server didn't answer. Try again."
    busy.value = false
  }
}

async function submit(): Promise<void> {
  if (busy.value) return
  error.value = choosing.value ? passwordProblem(password.value, again.value) : ''
  if (error.value) return
  busy.value = true
  try {
    if (session.state === 'mustChange') {
      await changePassword(current.value, password.value)
    } else {
      await (session.state === 'setup' ? setUp : signIn)(name.value, password.value)
      // A browser refuses the cookie of an http page when it holds one from https.
      if (!('name' in (await getSession()))) {
        error.value = 'Your browser did not keep the sign-in. If you have used cue over https here, open that address instead.'
        busy.value = false
        return
      }
    }
    // Still busy: the reload replaces this page.
    reloadPage()
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : "The server didn't answer. Try again."
    busy.value = false
    if (!(e instanceof ApiError)) return
    if (e.code === 'wrong_login') password.value = ''
    // Somebody else was first, so this becomes the sign-in page; the message stays.
    if (e.code === 'already_set_up') await session.load()
  }
}
</script>

<style scoped>
.gate { min-height: 100dvh; display: grid; place-items: center; padding: 24px 16px; box-sizing: border-box; color: var(--text-primary); font-family: var(--font-ui); }
.gate__card { width: 100%; max-width: 360px; box-sizing: border-box; }
.gate__wordmark { margin: 0 0 28px; font-size: 28px; font-weight: 800; letter-spacing: -0.04em; line-height: 1; color: var(--text-strong); }
.gate__wordmark span { display: inline-block; width: 7px; height: 7px; margin-left: 3px; border-radius: 50%; background: var(--accent); }
h1 { margin: 0 0 8px; font-size: 20px; font-weight: 700; letter-spacing: -0.01em; color: var(--text-strong); }
form { display: flex; flex-direction: column; }
label { display: flex; flex-direction: column; gap: 6px; margin-top: 16px; font-size: 13px; font-weight: 500; color: var(--text-secondary); }
/* 16px, or iOS zooms in on focus. */
input { height: 44px; padding: 0 12px; box-sizing: border-box; font: 400 16px var(--font-ui); color: var(--text-primary); background: var(--surface-1); border: 1px solid var(--border-strong); border-radius: var(--r-md); }
input:focus-visible { outline: 2px solid var(--accent-focus); outline-offset: 1px; }
.gate__text { margin: 0; font-size: 14px; line-height: 1.5; color: var(--text-tertiary); }
.gate__hint { margin: 6px 0 0; font-size: 12.5px; color: var(--text-muted); }
.gate__warning { margin: 18px 0 0; padding: 10px 12px; font-size: 13px; line-height: 1.45; color: var(--accent-text); background: var(--accent-tint); border-radius: var(--r-md); }
.gate__error { margin: 16px 0 0; font-size: 14px; line-height: 1.45; color: var(--text-danger); }
.gate__button { height: 44px; margin-top: 20px; padding: 0 20px; font: 600 15px var(--font-ui); color: var(--accent-on); background: var(--accent); border: 0; border-radius: var(--r-md); cursor: pointer; }
.gate__button:focus-visible { outline: 2px solid var(--text-strong); outline-offset: 2px; }
.gate__quiet { height: 44px; margin-top: 8px; font: 500 14px var(--font-ui); color: var(--text-tertiary); background: none; border: 0; border-radius: var(--r-md); cursor: pointer; }
.gate__quiet:focus-visible { outline: 2px solid var(--accent-focus); }
.gate__button:disabled, .gate__quiet:disabled { opacity: 0.6; cursor: default; }
</style>
