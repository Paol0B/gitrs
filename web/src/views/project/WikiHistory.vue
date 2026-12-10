<template>
  <div>
    <page-header :title="`${title} · History`" description="The changes to this page, newest first (at most 100).">
      <template #actions>
        <gl-button :to="pageUrl()">View page</gl-button>
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
    <ul v-else class="app-list">
      <li v-if="!commits.length" class="gl-p-4 gl-text-subtle">No history.</li>
      <li v-for="c in commits" :key="c.id" class="list-row">
        <div class="list-row-main">
          <div class="list-row-title">
            <router-link :to="{ path: pageUrl('/diff'), query: { version_id: c.id } }">{{ c.title || '(no message)' }}</router-link>
          </div>
          <div class="list-row-meta">{{ c.author_name }} · <time-ago :date="c.authored_date" /></div>
        </div>
        <router-link :to="{ path: pageUrl(), query: { version_id: c.id } }" class="gl-font-monospace gl-text-sm" :title="`View the page at ${c.short_id}`">{{ c.short_id }}</router-link>
      </li>
    </ul>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { wikiTitle, wikiUrl } from '../../wiki';

// /-/wikis/<slug>/history: each version links to its changes and to the page as it was.
export default {
  name: 'ProjectWikiHistory',
  components: { GlAlert, GlButton, GlLoadingIcon, PageHeader, TimeAgo },
  props: { project: { type: Object, required: true } },
  data: () => ({ commits: [], loading: true, error: '' }),
  computed: {
    slug() {
      return this.$route.params.slug;
    },
    title() {
      return wikiTitle(this.slug);
    },
  },
  async created() {
    document.title = `${this.title} · History · Wiki · gitrs`;
    try {
      this.commits = await api.get(`/-/projects/${this.project.id}/wikis/${encodeURIComponent(this.slug)}/history`);
    } catch (e) {
      this.error = e.status === 404 ? 'This page has no history.' : e.message;
    } finally {
      this.loading = false;
    }
  },
  methods: {
    pageUrl(suffix) {
      return wikiUrl(this.project, this.slug, suffix);
    },
  },
};
</script>
