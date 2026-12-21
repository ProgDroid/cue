<template>
  <div data-test="own-sources">
    <form data-test="anilist-form" @submit.prevent="save">
      <label>
        AniList name
        <input v-model="name" name="anilist" type="text" autocomplete="off" maxlength="40" spellcheck="false" required />
      </label>
      <p class="acct__note">
        Your anime statuses and scores are read from your public list every night.
        <template v-if="links.anilist">Connected · {{ lastRead(links.anilist) }}.</template>
      </p>
      <p v-if="links.anilist?.error && !busy && !error" class="acct__error" data-test="anilist-problem">
        {{ explain(links.anilist.error) }}
      </p>
      <div class="acct__actions">
        <button type="submit" :disabled="busy !== ''">Save</button>
        <button
          v-if="links.anilist" type="button" data-test="anilist-leave" :disabled="busy !== ''"
          @click="disconnect('anilist')"
        >Disconnect AniList</button>
      </div>
    </form>
    <template v-if="about === 'anilist'">
      <p v-if="busy" class="acct__done" role="status">{{ busy }}</p>
      <p v-if="done" class="acct__done" role="status">{{ done }}</p>
      <p v-if="error" class="acct__error" role="alert">{{ error }}</p>
    </template>
    <template v-if="links.plex || links.plexAvailable">
      <hr />
      <p v-if="!links.plex" class="acct__note" data-test="own-plex">
        Plex: not connected. {{ admin ? 'Choose your profile under People.' : 'An admin can choose your profile.' }}
      </p>
      <div v-else data-test="own-plex">
        <p class="acct__note">Plex: {{ links.plex.label }} · {{ lastRead(links.plex) }}</p>
        <p v-if="links.plex.error && !busy" class="acct__error" data-test="own-plex-problem">
          {{ explain(links.plex.error, admin) }}
        </p>
        <div class="acct__actions sources__leave">
          <button type="button" data-test="own-plex-leave" :disabled="busy !== ''" @click="disconnect('plex')">
            Disconnect Plex
          </button>
        </div>
      </div>
    </template>
    <template v-if="about === 'plex'">
      <p v-if="busy" class="acct__done" role="status">{{ busy }}</p>
      <p v-if="done" class="acct__done" role="status">{{ done }}</p>
      <p v-if="error" class="acct__error" role="alert">{{ error }}</p>
    </template>
  </div>
</template>

<script setup lang="ts">
import { ref, watch } from 'vue'
import { leave, setAniList, type Connections } from '@/api/connections'
import { ApiError, explain } from '@/api/http'
import { count, lastRead, removes } from '@/wording'

const props = defineProps<{ links: Connections; admin: boolean }>()
/** Something came or went. */
const emit = defineEmits<{ changed: [] }>()

const name = ref('')
/** Which of the two the words below are about. */
const about = ref<'plex' | 'anilist'>('anilist')
/** What is being done, while it is. */
const busy = ref('')
const done = ref('')
const error = ref('')
watch(() => props.links.anilist?.label, (label) => { name.value = label ?? '' }, { immediate: true })

async function attempt(source: 'plex' | 'anilist', what: string, work: () => Promise<string>): Promise<void> {
  if (busy.value) return
  about.value = source
  done.value = error.value = ''
  busy.value = what
  try {
    done.value = await work()
    emit('changed')
  } catch (e) {
    error.value = e instanceof Error ? e.message : 'Something went wrong.'
    if (e instanceof ApiError && e.code === 'changed_meanwhile') emit('changed')
  }
  busy.value = ''
}

async function save(): Promise<void> {
  const wanted = name.value.trim()
  const before = props.links.anilist?.label
  // Saving the same name only reads the list again.
  if (before !== undefined && before !== wanted && !window.confirm(removes('AniList', 'you'))) return
  await attempt('anilist', 'Reading from AniList…', async () => {
    const n = await setAniList(wanted)
    return `Read from AniList: ${count(n.titles, 'title')}, ${count(n.scores, 'score')}.`
  })
}

async function disconnect(source: 'plex' | 'anilist'): Promise<void> {
  const called = source === 'plex' ? 'Plex' : 'AniList'
  if (!window.confirm(removes(called, 'you'))) return
  await attempt(source, 'Disconnecting…', async () => {
    await leave(source)
    return `Disconnected from ${called}.`
  })
}
</script>

<style src="../design/account-cards.css"></style>
<style scoped>
.sources__leave { margin-top: 10px; }
</style>
