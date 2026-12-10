<template>
  <div :class="{ page: !project }">
    <page-header title="Snippets" :description="project ? 'Code and text shared in this project.' : 'Pieces of code and text, with one or more files.'">
      <template v-if="canCreate" #actions>
        <gl-button variant="confirm" :to="url('/new')">New snippet</gl-button>
      </template>
    </page-header>
    <nav-tabs v-if="!project && session.user" :items="tabs" />
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
    <empty-state v-else-if="!snippets.length" illustration="snippets" :title="explore ? 'There are no public snippets yet' : 'There are no snippets yet'" description="Snippets store and share bits of code and text.">
      <gl-button v-if="canCreate && !explore" variant="confirm" :to="url('/new')">New snippet</gl-button>
    </empty-state>
    <ul v-else class="app-list">
      <li v-for="s in snippets" :key="s.id" class="list-row">
        <gl-icon name="snippet" variant="subtle" />
        <div class="list-row-main">
          <div class="list-row-title">
            <router-link :to="url(`/${s.id}`)">{{ s.title }}</router-link>
            <gl-icon :name="visibilityOf(s).icon" :size="14" variant="subtle" :aria-label="visibilityOf(s).text" :title="visibilityOf(s).text" />
          </div>
          <div class="list-row-meta">
            ${{ s.id }} · created <time-ago :date="s.created_at" /><template v-if="s.author"> by <user-link :user="s.author" :size="16" /></template>
          </div>
        </div>
        <div class="list-row-side">
          <span class="list-stat" :title="`${s.files.length} files`"><gl-icon name="doc-text" :size="14" />{{ s.files.length }}</span>
          <span>Updated <time-ago :date="s.updated_at" /></span>
        </div>
      </li>
    </ul>
    <pager :info="pageInfo" />
  </div>
</template>

<script>
import { GlAlert, GlButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import EmptyState from '../../components/EmptyState.vue';
import NavTabs from '../../components/NavTabs.vue';
import PageHeader from '../../components/PageHeader.vue';
import Pager from '../../components/Pager.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { session } from '../../session';
import { snippetApi, snippetUrl } from '../../snippets';
import { accessLevel, ACCESS, visibilityOf } from '../../utils';

// Personal snippets (/-/snippets: yours, or ?tab=explore for the public ones) or a project's.
export default {
  name: 'SnippetList',
  components: { EmptyState, GlAlert, GlButton, GlIcon, GlLoadingIcon, NavTabs, PageHeader, Pager, TimeAgo, UserLink },
  props: { project: { type: Object, default: null } },
  data: () => ({ session, snippets: [], pageInfo: null, loading: true, error: '' }),
  computed: {
    // Anonymous visitors only see the public ones.
    explore() {
      return !this.project && (this.$route.query.tab === 'explore' || !session.user);
    },
    canCreate() {
      return this.project ? accessLevel(this.project) >= ACCESS.REPORTER : Boolean(session.user);
    },
    tabs() {
      return [
        { text: 'Your snippets', to: { query: {} }, active: !this.explore },
        { text: 'Explore', to: { query: { tab: 'explore' } }, active: this.explore },
      ];
    },
  },
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  methods: {
    visibilityOf,
    url(suffix) {
      return snippetUrl(this.project, null, suffix);
    },
    async load() {
      document.title = 'Snippets · gitrs';
      this.loading = true;
      this.error = '';
      try {
        const r = await api.page(this.explore ? '/snippets/public' : snippetApi(this.project), { page: this.$route.query.page || 1, per_page: 20 });
        this.snippets = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>
