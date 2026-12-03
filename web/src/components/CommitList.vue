<template>
  <div>
    <p v-if="!commits.length" class="gl-text-subtle">No commits.</p>
    <div v-for="day in days" :key="day.date" class="gl-mb-4">
      <div class="gl-mb-2 gl-font-bold gl-text-subtle">{{ day.date }}</div>
      <ul class="app-list">
        <li
          v-for="c in day.commits"
          :key="c.id"
          class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3 last:gl-border-b-0"
        >
          <div class="gl-min-w-0 gl-grow">
            <router-link :to="url(`/-/commit/${c.id}`)" class="gl-font-bold gl-text-default">{{ c.title }}</router-link>
            <div class="gl-text-sm gl-text-subtle">
              {{ c.author_name }} authored <time-ago :date="c.authored_date" />
            </div>
          </div>
          <code class="gl-text-sm">{{ c.short_id }}</code>
          <gl-clipboard-button :text="c.id" title="Copy commit SHA" size="small" category="tertiary" />
          <gl-button :to="url(`/-/tree/${c.id}`)" icon="folder-open" size="small" title="Browse files" aria-label="Browse files" />
        </li>
      </ul>
    </div>
  </div>
</template>

<script>
import { GlButton, GlClipboardButton } from '@gitlab/ui';
import { formatDay, projectUrl } from '../utils';
import TimeAgo from './TimeAgo.vue';

export default {
  name: 'CommitList',
  components: { GlButton, GlClipboardButton, TimeAgo },
  props: {
    commits: { type: Array, required: true },
    project: { type: Object, required: true },
  },
  computed: {
    days() {
      const out = [];
      this.commits.forEach((c) => {
        const date = formatDay(c.committed_date || c.created_at);
        if (!out.length || out[out.length - 1].date !== date) out.push({ date, commits: [] });
        out[out.length - 1].commits.push(c);
      });
      return out;
    },
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
  },
};
</script>
