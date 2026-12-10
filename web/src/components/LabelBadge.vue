<template>
  <router-link v-if="to" :to="to" class="hover:gl-no-underline">
    <gl-label :background-color="color" :title="name" :description="description" :scoped="name.includes('::')" />
  </router-link>
  <gl-label v-else :background-color="color" :title="name" :description="description" :scoped="name.includes('::')" />
</template>

<script>
import { GlLabel } from '@gitlab/ui';

// A label by name; color/description come from the project label list when available.
export default {
  name: 'LabelBadge',
  components: { GlLabel },
  props: {
    name: { type: String, required: true },
    labels: { type: Array, default: () => [] },
    to: { type: [String, Object], default: null },
  },
  computed: {
    label() {
      return this.labels.find((l) => l.name === this.name) || {};
    },
    color() {
      return this.label.color || '#6699cc';
    },
    description() {
      return this.label.description || '';
    },
  },
};
</script>
