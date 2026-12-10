<template>
  <span v-if="!user" class="gl-text-subtle">{{ fallback }}</span>
  <router-link v-else :to="`/${user.username}`" class="gl-inline-flex gl-items-center gl-gap-2 gl-text-default" :title="`@${user.username}`">
    <gl-avatar :src="avatar" :entity-name="user.name || user.username" :entity-id="user.id" :size="size" />
    <span v-if="showName" class="gl-font-bold">{{ user.name || user.username }}</span>
    <span v-if="showUsername" class="gl-text-subtle">@{{ user.username }}</span>
  </router-link>
</template>

<script>
import { GlAvatar } from '@gitlab/ui';
import { avatarSrc } from '../utils';

export default {
  name: 'UserLink',
  components: { GlAvatar },
  props: {
    user: { type: Object, default: null },
    size: { type: Number, default: 24 },
    showName: { type: Boolean, default: true },
    showUsername: { type: Boolean, default: false },
    fallback: { type: String, default: 'Unknown user' },
  },
  computed: {
    avatar() {
      return avatarSrc(this.user.avatar_url);
    },
  },
};
</script>
