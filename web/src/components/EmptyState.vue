<template>
  <div class="empty-state">
    <!-- GitLab's own empty-state illustrations, inlined so they follow the color mode. -->
    <safe-html v-if="svg" class="empty-state-image" :html="svg" aria-hidden="true" />
    <h2 class="empty-state-title">{{ title }}</h2>
    <p v-if="description" class="empty-state-text">{{ description }}</p>
    <div v-if="$slots.default" class="gl-flex gl-flex-wrap gl-justify-center gl-gap-3"><slot /></div>
  </div>
</template>

<script>
import commit from '@gitlab/svgs/dist/illustrations/empty-state/empty-commit-md.svg?raw';
import groups from '@gitlab/svgs/dist/illustrations/empty-state/empty-groups-md.svg?raw';
import issues from '@gitlab/svgs/dist/illustrations/empty-state/empty-issues-md.svg?raw';
import labels from '@gitlab/svgs/dist/illustrations/empty-state/empty-labels-md.svg?raw';
import mergeRequests from '@gitlab/svgs/dist/illustrations/empty-state/empty-merge-requests-md.svg?raw';
import milestone from '@gitlab/svgs/dist/illustrations/empty-state/empty-milestone-md.svg?raw';
import packages from '@gitlab/svgs/dist/illustrations/empty-state/empty-package-md.svg?raw';
import pipeline from '@gitlab/svgs/dist/illustrations/empty-state/empty-pipeline-md.svg?raw';
import projects from '@gitlab/svgs/dist/illustrations/empty-state/empty-projects-md.svg?raw';
import search from '@gitlab/svgs/dist/illustrations/empty-state/empty-search-md.svg?raw';
import snippets from '@gitlab/svgs/dist/illustrations/empty-state/empty-snippets-md.svg?raw';
import variables from '@gitlab/svgs/dist/illustrations/empty-state/empty-variables-md.svg?raw';
import wiki from '@gitlab/svgs/dist/illustrations/empty-state/empty-wiki-md.svg?raw';
import todos from '@gitlab/svgs/dist/illustrations/empty-todos-all-done-md.svg?raw';
import SafeHtml from './SafeHtml.vue';

const ILLUSTRATIONS = { commit, groups, issues, labels, mergeRequests, milestone, packages, pipeline, projects, search, snippets, variables, todos, wiki };

export default {
  name: 'EmptyState',
  components: { SafeHtml },
  props: {
    illustration: { type: String, default: null }, // a key of ILLUSTRATIONS
    title: { type: String, required: true },
    description: { type: String, default: '' },
  },
  computed: {
    svg() {
      return ILLUSTRATIONS[this.illustration] || null;
    },
  },
};
</script>
