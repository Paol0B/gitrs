<template>
  <router-link v-if="to" :to="to" class="hover:gl-no-underline">
    <gl-badge :variant="s.variant" :icon="s.icon">{{ s.text }}</gl-badge>
  </router-link>
  <gl-badge v-else :variant="s.variant" :icon="s.icon">{{ s.text }}</gl-badge>
</template>

<script>
import { GlBadge } from '@gitlab/ui';
import { ciStatus } from '../utils';

export default {
  name: 'StatusBadge',
  components: { GlBadge },
  props: {
    status: { type: String, default: null },
    to: { type: String, default: null },
  },
  computed: {
    s() {
      return ciStatus(this.status);
    },
  },
};
</script>
