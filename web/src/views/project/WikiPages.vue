<template>
  <div>
    <page-header title="All pages" description="The pages of this project's wiki, by path.">
      <template v-if="canWrite" #actions>
        <gl-button variant="confirm" :to="pageUrl('-/new')">New page</gl-button>
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
    <empty-state v-else-if="!rows.length" illustration="wiki" title="This wiki has no pages yet">
      <gl-button v-if="canWrite" variant="confirm" :to="{ path: pageUrl('-/new'), query: { title: 'home' } }">Create your first page</gl-button>
    </empty-state>
    <ul v-else class="app-list">
      <li v-for="r in rows" :key="`${r.depth}:${r.slug || r.title}`" class="gl-flex gl-items-center gl-gap-2 gl-py-3 gl-pr-4" :style="{ paddingLeft: `${1 + r.depth * 1.5}rem` }">
        <gl-icon :name="r.dir && !r.slug ? 'folder-o' : 'doc-text'" variant="subtle" />
        <router-link v-if="r.slug" :to="pageUrl(r.slug)">{{ r.title }}</router-link>
        <span v-else>{{ r.title }}</span>
      </li>
    </ul>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import EmptyState from '../../components/EmptyState.vue';
import PageHeader from '../../components/PageHeader.vue';
import { accessLevel, ACCESS } from '../../utils';
import { wikiApi, wikiTree, wikiUrl } from '../../wiki';

// /-/wikis/-/pages: every page of the wiki as a tree of paths.
export default {
  name: 'ProjectWikiPages',
  components: { EmptyState, GlAlert, GlButton, GlIcon, GlLoadingIcon, PageHeader },
  props: { project: { type: Object, required: true } },
  data: () => ({ rows: [], loading: true, error: '' }),
  computed: {
    canWrite() {
      return accessLevel(this.project) >= ACCESS.DEVELOPER;
    },
  },
  async created() {
    document.title = 'All pages · Wiki · gitrs';
    try {
      this.rows = wikiTree((await api.get(wikiApi(this.project))).map((p) => p.slug));
    } catch (e) {
      this.error = e.message;
    } finally {
      this.loading = false;
    }
  },
  methods: {
    pageUrl(slug) {
      return wikiUrl(this.project, slug);
    },
  },
};
</script>
