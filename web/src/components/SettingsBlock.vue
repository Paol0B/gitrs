<template>
  <section :id="anchor" class="settings-block" :class="{ open, danger }">
    <div class="settings-block-head" @click="toggle">
      <gl-icon name="chevron-right" class="settings-block-chevron" />
      <div class="gl-min-w-0 gl-grow">
        <h2><button type="button" :aria-expanded="String(open)" :aria-controls="`${anchor}-body`">{{ title }}</button></h2>
        <p v-if="description || $slots.description"><slot name="description">{{ description }}</slot></p>
      </div>
      <span class="settings-block-hint">{{ open ? 'Collapse' : 'Expand' }}</span>
    </div>
    <div v-show="open" :id="`${anchor}-body`" class="settings-block-body"><slot /></div>
  </section>
</template>

<script>
import { GlIcon } from '@gitlab/ui';
import { readLocal, writeLocal } from '../utils';

// One topic of a settings page. The less used ones start collapsed, so a page reads as a list of
// topics, not a wall of forms; what the user opens or closes stays that way, and a link to the
// block (#anchor) opens it.
export default {
  name: 'SettingsBlock',
  components: { GlIcon },
  props: {
    title: { type: String, required: true },
    description: { type: String, default: '' },
    expanded: { type: Boolean, default: false },
    danger: { type: Boolean, default: false },
  },
  data() {
    const anchor = this.title.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
    // Per kind of page (the route pattern), not per project: "Advanced" of a project is not a group's.
    const key = `gitrs:settings:${this.$route.matched.map((r) => r.path).pop()}:${anchor}`;
    return { anchor, key, open: readLocal(key, this.expanded) };
  },
  watch: {
    '$route.hash': 'reveal',
  },
  mounted() {
    this.reveal();
  },
  methods: {
    reveal() {
      if (this.$route.hash !== `#${this.anchor}`) return;
      this.open = true;
      this.$nextTick(() => this.$el.scrollIntoView());
    },
    toggle() {
      this.open = !this.open;
      writeLocal(this.key, this.open);
    },
  },
};
</script>
