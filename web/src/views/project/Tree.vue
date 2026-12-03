<template>
  <div>
    <gl-loading-icon v-if="!ref" size="md" class="gl-my-5" />
    <tree-browser v-else :project="project" :ref-name="ref" :path="path" />
  </div>
</template>

<script>
import { GlLoadingIcon } from '@gitlab/ui';
import TreeBrowser from '../../components/TreeBrowser.vue';
import { splitRefPath } from '../../refs';

export default {
  name: 'ProjectTree',
  components: { GlLoadingIcon, TreeBrowser },
  props: { project: { type: Object, required: true } },
  data: () => ({ ref: '', path: '' }),
  watch: {
    '$route.params.refpath': {
      immediate: true,
      async handler(refpath) {
        const r = await splitRefPath(this.project, refpath);
        if (refpath !== this.$route.params.refpath) return; // a newer navigation won
        this.ref = r.ref;
        this.path = r.path;
      },
    },
  },
};
</script>
