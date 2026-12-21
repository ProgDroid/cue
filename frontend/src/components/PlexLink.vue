<template>
  <div v-if="link || available" class="plex" :data-test="`plex-${person.id}`">
    <div class="plex__row">
      <span v-if="link">Plex: <strong>{{ link.label }}</strong> · {{ lastRead(link) }}</span>
      <span v-else>Plex: not connected</span>
      <div class="acct__actions plex__actions">
        <button
          v-if="available" type="button" data-test="plex-choose" :disabled="busy !== ''"
          :aria-label="about(link ? 'Change' : 'Connect')" @click="choose"
        >
          {{ link ? 'Change' : 'Connect' }}
        </button>
        <button
          v-if="link && available" type="button" data-test="plex-again" :disabled="busy !== ''"
          :aria-label="about('Read again')" @click="read(null)"
        >Read again</button>
        <button
          v-if="link" type="button" data-test="plex-leave" :disabled="busy !== ''"
          :aria-label="about('Disconnect')" @click="disconnect"
        >
          Disconnect
        </button>
      </div>
    </div>
    <p v-if="link?.error && !busy && !error" class="acct__error" data-test="plex-problem">{{ explain(link.error) }}</p>
    <form v-if="profiles" data-test="plex-form" @submit.prevent="connect">
      <label>
        Plex profile for {{ person.name }}
        <select v-model="chosen" name="profile" required>
          <option value="" disabled>Choose a profile</option>
          <option v-for="p in profiles" :key="p.id" :value="p.id" :disabled="obstacle(p) !== ''">
            {{ p.name }}{{ obstacle(p) }}
          </option>
        </select>
      </label>
      <div class="acct__actions">
        <button type="submit" :disabled="busy !== '' || chosen === ''">Connect</button>
        <button type="button" :disabled="busy !== ''" @click="profiles = null">Cancel</button>
      </div>
    </form>
    <p v-if="busy" class="acct__done" role="status">{{ busy }}</p>
    <p v-if="done" class="acct__done" role="status">{{ done }}</p>
    <p v-if="error" class="acct__error" role="alert">{{ error }}</p>
  </div>
</template>

<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { connectPlex, disconnectPlex, getProfiles, type Profile } from '@/api/connections'
import { ApiError, explain } from '@/api/http'
import type { Person } from '@/api/users'
import { count, lastRead, removes } from '@/wording'

const props = defineProps<{ person: Person; people: Person[]; available: boolean }>()
/** Something came or went for this person. */
const emit = defineEmits<{ changed: [] }>()

const link = computed(() => props.person.plex ?? null)
const profiles = ref<Profile[] | null>(null)
const chosen = ref('')
/** What is being done, while it is. */
const busy = ref('')
const done = ref('')
const error = ref('')

// A night that failed since: what came in before is old news.
watch(() => link.value?.error, (problem) => { if (problem) done.value = '' })

/** Every row has these buttons, so say whose they are to whoever cannot see it. */
const about = (what: string) => `${what}: Plex for ${props.person.name}`

/** Why a profile cannot be picked, as it stands after its name. */
function obstacle(p: Profile): string {
  if (p.takenBy !== null && p.takenBy !== props.person.id) {
    const who = props.people.find((other) => other.id === p.takenBy)?.name ?? 'somebody else'
    return ` (${who} has it)`
  }
  // The main profile is read without switching to it, so its PIN is not in the way.
  return p.pin && !p.main ? ' (has a PIN)' : ''
}

async function attempt(what: string, work: () => Promise<string>): Promise<void> {
  if (busy.value) return
  done.value = error.value = ''
  busy.value = what
  try {
    done.value = await work()
  } catch (e) {
    error.value = e instanceof Error ? e.message : 'Something went wrong.'
    if (e instanceof ApiError && e.code === 'changed_meanwhile') {
      profiles.value = null
      emit('changed')
    }
  }
  busy.value = ''
}

const choose = () => attempt('Asking Plex for the profiles…', async () => {
  profiles.value = await getProfiles()
  chosen.value = profiles.value.find((p) => p.takenBy === props.person.id)?.id ?? ''
  return ''
})

/** Read a profile now; null for the one already connected. */
const read = (profile: string | null) => attempt('Reading from Plex…', async () => {
  const n = await connectPlex(props.person.id, profile)
  profiles.value = null
  emit('changed')
  if (n.films + n.shows === 0) return 'Nothing has been played on this profile. Is it the right one?'
  return `Read from Plex: ${count(n.films, 'film')} and ${count(n.shows, 'show')} played.`
})

async function connect(): Promise<void> {
  const current = profiles.value?.find((p) => p.takenBy === props.person.id)?.id
  // Choosing the same profile again removes nothing, nor does choosing one after theirs was
  // lost. Somebody else may have connected them since this page was opened.
  const replaces = (link.value !== null || current !== undefined)
    && chosen.value !== current && link.value?.error !== 'profile_lost'
  if (replaces && !window.confirm(removes('Plex', props.person.name))) return
  await read(chosen.value)
}

async function disconnect(): Promise<void> {
  if (!window.confirm(removes('Plex', props.person.name))) return
  await attempt('Disconnecting…', async () => {
    await disconnectPlex(props.person.id)
    profiles.value = null
    emit('changed')
    return 'Disconnected from Plex.'
  })
}
</script>

<style src="../design/account-cards.css"></style>
<style scoped>
.plex { margin-top: 8px; color: var(--text-secondary); }
.plex__row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.plex__row strong { font-weight: 600; color: var(--text-primary); overflow-wrap: anywhere; }
.plex__actions { margin-left: auto; }
.plex form { margin-top: 10px; }
</style>
