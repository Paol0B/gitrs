<template>
  <nav class="gl-flex gl-min-w-0 gl-flex-wrap gl-items-center gl-gap-1 gl-font-bold" aria-label="Path">
    <router-link :to="treeUrl('')">{{ project.path }}</router-link>
    <template v-for="(crumb, i) in crumbs">
      <span :key="`s${i}`" class="gl-text-subtle">/</span>
      <router-link v-if="i < crumbs.length - 1 || linkLast" :key="`c${i}`" :to="treeUrl(crumb.path)">{{ crumb.name }}</router-link>
      <span v-else :key="`c${i}`">{{ crumb.name }}</span>
    </template>
    <gl-clipboard-button v-if="path" :text="path" title="Copy path" size="small" category="tertiary" />
  </nav>
</template>

<script>
import { GlClipboardButton } from '@gitlab/ui';
import { refUrl } from '../utils';

export default {
  name: 'PathBreadcrumb',
  components: { GlClipboardButton },
  props: {
    project: { type: Object, required: true },
    refName: { type: String, required: true },
    path: { type: String, default: '' },
    linkLast: { type: Boolean, default: false },
  },
  computed: {
    crumbs() {
      const parts = this.path ? this.path.split('/') : [];
      return parts.map((name, i) => ({ name, path: parts.slice(0, i + 1).join('/') }));
    },
  },
  methods: {
    treeUrl(path) {
      return refUrl(this.project, 'tree', this.refName, path);
    },
  },
};
</script>
