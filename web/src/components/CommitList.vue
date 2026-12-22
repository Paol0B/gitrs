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
            <signature-badge v-if="signatures[c.id]" :signature="signatures[c.id]" class="gl-ml-2" />
            <div class="gl-text-sm gl-text-subtle">
              <commit-author :commit="c" /> authored <time-ago :date="c.authored_date" />
              <!-- The signature badge vouches for the committer. -->
              <template v-if="c.committer_name && c.committer_name !== c.author_name">
                · <router-link v-if="c.committer" :to="`/${c.committer.username}`" class="gl-font-bold gl-text-default">{{ c.committer_name }}</router-link>
                <span v-else class="gl-font-bold">{{ c.committer_name }}</span> committed
              </template>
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
import { api } from '../api';
import { signatureQueries } from '../identity';
import { formatDay, projectUrl } from '../utils';
import CommitAuthor from './CommitAuthor.vue';
import SignatureBadge from './SignatureBadge.vue';
import TimeAgo from './TimeAgo.vue';

export default {
  name: 'CommitList',
  components: { CommitAuthor, GlButton, GlClipboardButton, SignatureBadge, TimeAgo },
  props: {
    commits: { type: Array, required: true },
    project: { type: Object, required: true },
  },
  data: () => ({ signatures: {}, seq: 0 }),
  computed: {
    // Some parents pass a new array on every render: refetch only when the commits change.
    shas() {
      return this.commits.map((c) => c.id).join(',');
    },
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
  watch: {
    shas: { handler: 'loadSignatures', immediate: true },
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    // Unsigned commits are absent from the answer: no badge.
    async loadSignatures() {
      const seq = ++this.seq;
      const found = {};
      try {
        for (const q of signatureQueries(this.commits.map((c) => c.id))) Object.assign(found, await api.get(`/-/projects/${this.project.id}/commit_signatures?${q}`));
      } catch {
        // Badges are decoration: the list works without them.
      }
      if (seq === this.seq) this.signatures = Object.freeze(found);
    },
  },
};
</script>
