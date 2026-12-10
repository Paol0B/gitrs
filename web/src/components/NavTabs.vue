<template>
  <ul class="nav gl-tabs-nav gl-mb-4" role="tablist">
    <li v-for="item in items" :key="item.text" class="nav-item" role="presentation">
      <router-link
        :to="item.to"
        role="tab"
        :aria-selected="String(active(item))"
        class="nav-link gl-tab-nav-item"
        :class="{ 'active gl-tab-nav-item-active': active(item) }"
      >
        {{ item.text }}
        <gl-badge v-if="item.count !== undefined && item.count !== null" variant="neutral" class="gl-tab-counter-badge">
          {{ item.count }}
        </gl-badge>
      </router-link>
    </li>
  </ul>
</template>

<script>
import { GlBadge } from '@gitlab/ui';

// Router-linked tabs: items [{text, to, count?, active?}].
export default {
  name: 'NavTabs',
  components: { GlBadge },
  props: { items: { type: Array, required: true } },
  methods: {
    active(item) {
      if (item.active !== undefined) return item.active;
      return this.$router.resolve(item.to).route.path === this.$route.path;
    },
  },
};
</script>
