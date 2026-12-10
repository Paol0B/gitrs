<template>
  <div>
    <page-header :title="`${title} · Changes`">
      <template v-if="commit" #description>
        {{ commit.title }} · {{ commit.author_name }} <time-ago :date="commit.authored_date" />
      </template>
      <template #actions>
        <gl-button :to="{ path: pageUrl(), query: { version_id: version } }">View this version</gl-button>
        <gl-button :to="pageUrl('/history')">Page history</gl-button>
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="file === null" size="md" class="gl-my-5" />
    <diff-file v-else :file="file" :project="project" />
  </div>
</template>

<script>
import { GlAlert, GlButton, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import DiffFile from '../../components/DiffFile.vue';
import PageHeader from '../../components/PageHeader.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { wikiTitle, wikiUrl } from '../../wiki';

// /-/wikis/<slug>/diff?version_id=<sha>: what that commit changed in the page.
export default {
  name: 'ProjectWikiDiff',
  components: { DiffFile, GlAlert, GlButton, GlLoadingIcon, PageHeader, TimeAgo },
  props: { project: { type: Object, required: true } },
  data: () => ({ file: null, commit: null, error: '' }),
  computed: {
    slug() {
      return this.$route.params.slug;
    },
    version() {
      return this.$route.query.version_id || '';
    },
    title() {
      return wikiTitle(this.slug);
    },
  },
  watch: {
    version: { handler: 'load', immediate: true },
  },
  methods: {
    pageUrl(suffix) {
      return wikiUrl(this.project, this.slug, suffix);
    },
    async load() {
      document.title = `${this.title} · Changes · Wiki · gitrs`;
      this.file = null;
      this.error = '';
      if (!this.version) {
        this.error = 'No version given.';
        return;
      }
      const base = `/-/projects/${this.project.id}/wikis/${encodeURIComponent(this.slug)}`;
      try {
        const [d, history] = await Promise.all([api.get(`${base}/diff`, { version: this.version }), api.get(`${base}/history`).catch(() => [])]);
        this.commit = history.find((c) => c.id.startsWith(this.version)) || null;
        const path = `${this.slug}.md`;
        // The diff is `git show` output: its headers say whether the page was created or deleted.
        this.file = { diff: d.diff, old_path: path, new_path: path, new_file: /^new file mode/m.test(d.diff), deleted_file: /^deleted file mode/m.test(d.diff) };
      } catch (e) {
        this.error = e.status === 404 ? 'This version does not exist.' : e.message;
      }
    },
  },
};
</script>
