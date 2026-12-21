<template>
  <template v-if="session.state === 'in'">
    <AppHeader />
    <RouterView />
  </template>
  <AccountGate v-else />
</template>

<script setup lang="ts">
import AppHeader from '@/components/AppHeader.vue'
import { useSession } from '@/stores/session'
import AccountGate from '@/views/AccountGate.vue'

const session = useSession()
void session.load()
</script>
