<template>
  <template v-if="session.state === 'in'">
    <AppHeader />
    <RouterView />
  </template>
  <AccountGate v-else />
</template>

<script setup lang="ts">
import { onMounted, onUnmounted } from 'vue'
import AppHeader from '@/components/AppHeader.vue'
import { useSession } from '@/stores/session'
import AccountGate from '@/views/AccountGate.vue'

const session = useSession()
void session.load()

const onVisible = () => { if (document.visibilityState === 'visible') void session.check() }
const onShow = (e: PageTransitionEvent) => { if (e.persisted) void session.check() }
onMounted(() => {
  document.addEventListener('visibilitychange', onVisible)
  window.addEventListener('pageshow', onShow)
})
onUnmounted(() => {
  document.removeEventListener('visibilitychange', onVisible)
  window.removeEventListener('pageshow', onShow)
})
</script>
