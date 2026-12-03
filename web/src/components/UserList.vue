<template>
  <div class="gl-flex gl-flex-col gl-gap-2">
    <user-link v-for="u in users || []" :key="u.id" :user="u" />
    <span v-if="!users || !users.length" class="gl-text-subtle">None</span>
  </div>
</template>

<script>
import UserLink from './UserLink.vue';

export default { name: 'UserList', components: { UserLink }, props: { users: { type: Array, default: () => [] } } };
</script>
