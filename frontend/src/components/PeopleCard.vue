<template>
  <section class="acct" aria-labelledby="people-title">
    <h2 id="people-title">People</h2>
    <ul class="people">
      <li v-for="p in people" :key="p.id" :data-test="`person-${p.id}`">
        <div class="people__row">
          <span class="people__name">{{ p.name }}</span>
          <span v-if="p.admin" class="people__tag">admin</span>
          <span v-if="p.name === session.name" class="people__tag">you</span>
          <!-- None of these on one's own row: somebody else demotes or removes you, and your
               own password is changed with the current one. -->
          <div v-else class="acct__actions people__actions">
            <button type="button" data-test="reset" :disabled="busy" @click="openReset(p.id)">Reset password</button>
            <button type="button" data-test="admin" :disabled="busy" @click="toggleAdmin(p)">
              {{ p.admin ? 'Remove as admin' : 'Make admin' }}
            </button>
            <button type="button" data-test="remove" :disabled="busy" @click="remove(p)">Remove</button>
          </div>
        </div>
        <PlexLink :person="p" :people="people" :available="plexAvailable" @changed="sourceChanged(p)" />
        <p v-if="p.anilist?.error" class="acct__note people__anilist" :data-test="`anilist-${p.id}`">
          Their AniList list could not be read last time. Under Settings, their own account says why.
        </p>
        <form v-if="resetting === p.id" class="people__reset" data-test="reset-form" @submit.prevent="reset(p)">
          <label>
            New first password for {{ p.name }}
            <input v-model="resetTo" name="reset" type="text" autocomplete="off" spellcheck="false" required />
          </label>
          <div class="acct__actions">
            <button type="submit" :disabled="busy">Save</button>
            <button type="button" @click="resetting = null">Cancel</button>
          </div>
        </form>
      </li>
    </ul>
    <hr />
    <form data-test="add-person" @submit.prevent="add">
      <label>
        Name
        <input v-model="name" name="name" type="text" autocomplete="off" maxlength="40" spellcheck="false" required />
      </label>
      <label>
        First password (at least 10 characters)
        <input v-model="password" name="password" type="text" autocomplete="off" spellcheck="false" required />
      </label>
      <p class="acct__note">They choose their own when they first sign in.</p>
      <div class="acct__actions"><button type="submit" :disabled="busy">Add person</button></div>
    </form>
    <p v-if="done" class="acct__done" role="status">{{ done }}</p>
    <p v-if="error" class="acct__error" role="alert">{{ error }}</p>
  </section>
</template>

<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { addPerson, getPeople, removePerson, resetPassword, setAdmin, type Person } from '@/api/users'
import { passwordProblem } from '@/passwords'
import { useSession } from '@/stores/session'
import PlexLink from './PlexLink.vue'

defineProps<{ plexAvailable: boolean }>()
/** Somebody's Plex came or went; whether it was one's own. */
const emit = defineEmits<{ changed: [own: boolean] }>()

const session = useSession()
const people = ref<Person[]>([])
const name = ref('')
const password = ref('')
const resetting = ref<number | null>(null)
const resetTo = ref('')
const busy = ref(false)
const done = ref('')
const error = ref('')

/** Do one thing, say what came of it, and show the list as it is now either way. */
async function attempt(work: () => Promise<string>): Promise<void> {
  if (busy.value) return
  done.value = ''
  error.value = ''
  busy.value = true
  try {
    done.value = await work()
  } catch (e) {
    error.value = e instanceof Error ? e.message : 'Something went wrong.'
  }
  try {
    people.value = await getPeople()
  } catch (e) {
    error.value ||= e instanceof Error ? e.message : 'The list could not be loaded.'
  }
  busy.value = false
}

const check = (chosen: string) => {
  const problem = passwordProblem(chosen, chosen)
  if (problem) throw new Error(problem)
}

const add = () => attempt(async () => {
  check(password.value)
  const added = name.value.trim()
  await addPerson(added, password.value)
  name.value = password.value = ''
  return `${added} can sign in now.`
})

function openReset(id: number): void {
  resetting.value = id
  resetTo.value = ''
}

const reset = (p: Person) => attempt(async () => {
  check(resetTo.value)
  await resetPassword(p.id, resetTo.value)
  resetting.value = null
  return `${p.name} has a new password and is signed out everywhere.`
})

const toggleAdmin = (p: Person) => attempt(async () => {
  await setAdmin(p.id, !p.admin)
  return p.admin ? `${p.name} is no longer an admin.` : `${p.name} is an admin now.`
})

async function remove(p: Person): Promise<void> {
  if (!window.confirm(`Remove ${p.name}? Their ratings and statuses are deleted too.`)) return
  await attempt(async () => {
    await removePerson(p.id)
    return `${p.name} was removed.`
  })
}

/** Show the list as it is now. */
async function refresh(): Promise<void> {
  await attempt(() => Promise.resolve(''))
}

async function sourceChanged(p: Person): Promise<void> {
  emit('changed', p.name === session.name)
  await refresh()
}

defineExpose({ refresh })
onMounted(refresh)
</script>

<style src="../design/account-cards.css"></style>
<style scoped>
.people { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 14px; }
.people__row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.people__name { font-size: 14px; font-weight: 600; color: var(--text-strong); overflow-wrap: anywhere; }
.people__tag { padding: 1px 7px; font-size: 11.5px; color: var(--text-tertiary); border: 1px solid var(--border-strong); border-radius: var(--r-pill); }
.people__actions { margin-left: auto; }
.people__reset { margin-top: 10px; }
.people__anilist { margin-top: 8px; }
</style>
