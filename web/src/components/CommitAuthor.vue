<template>
  <user-link v-if="commit.author" :user="commit.author" :size="size" :show-name="showName" />
  <span v-else class="gl-inline-flex gl-items-center gl-gap-2">
    <gl-avatar :entity-name="commit.author_name" :entity-id="entityId" :size="size" />
    <span v-if="showName" class="gl-font-bold">{{ commit.author_name }}</span>
  </span>
</template>

<script>
import { GlAvatar } from '@gitlab/ui';
import { hashId } from '../palette';
import UserLink from './UserLink.vue';

// Author of a commit: the matched account (`commit.author`), else initials of `author_name`.
export default {
  name: 'CommitAuthor',
  components: { GlAvatar, UserLink },
  props: {
    commit: { type: Object, required: true },
    size: { type: Number, default: 16 },
    showName: { type: Boolean, default: true },
  },
  computed: {
    entityId() {
      return hashId(this.commit.author_email || this.commit.author_name);
    },
  },
};
</script>
