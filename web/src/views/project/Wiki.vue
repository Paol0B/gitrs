<template>
  <div>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
    <empty-state
      v-else-if="html === null && !pages.length"
      illustration="wiki"
      title="Get started with wikis"
      description="Use the wiki to share documentation and other information about this project. A wiki is a separate Git repository."
    >
      <gl-button v-if="canWrite" variant="confirm" :to="newUrl">Create your first page</gl-button>
    </empty-state>
    <div v-else class="gl-flex gl-flex-col gl-gap-6 lg:gl-flex-row lg:gl-items-start">
      <div class="gl-min-w-0 gl-grow">
        <page-header :title="title">
          <template v-if="last" #description>
            Last edited by {{ last.author_name }} <time-ago :date="last.authored_date" />
          </template>
          <template #actions>
            <template v-if="canWrite">
              <gl-button v-if="html !== null && !version" icon="pencil" :to="url('/edit')">Edit</gl-button>
              <gl-button :to="newUrl">New page</gl-button>
            </template>
            <gl-button v-if="html !== null" :to="url('/history')">Page history</gl-button>
            <gl-button v-if="canWrite && html !== null && !version" variant="danger" category="secondary" icon="remove" aria-label="Delete page" title="Delete page" @click="remove" />
          </template>
        </page-header>
        <gl-alert v-if="version" variant="info" :dismissible="false" class="gl-mb-4">
          You are viewing the version {{ version.slice(0, 8) }} of this page. <router-link :to="url()">View the current version</router-link>
        </gl-alert>
        <div v-if="html === null" class="gl-py-6 gl-text-center">
          <p>This page does not exist.</p>
          <gl-button v-if="canWrite" variant="confirm" :to="newUrl">Create this page</gl-button>
        </div>
        <markdown-view v-else :html="html" :uploads-base="rawBase" />
      </div>
      <wiki-sidebar :project="project" :pages="pages" :current="slug" />
    </div>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import EmptyState from '../../components/EmptyState.vue';
import MarkdownView from '../../components/MarkdownView.vue';
import PageHeader from '../../components/PageHeader.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import WikiSidebar from '../../components/WikiSidebar.vue';
import { accessLevel, ACCESS, projectUrl } from '../../utils';
import { wikiApi, wikiRaw, wikiTitle, wikiUrl } from '../../wiki';

// A wiki page (/-/wikis/<slug>, ?version_id=<sha> for an old version), rendered by the server.
export default {
  name: 'ProjectWiki',
  components: { EmptyState, GlAlert, GlButton, GlLoadingIcon, MarkdownView, PageHeader, TimeAgo, WikiSidebar },
  props: { project: { type: Object, required: true } },
  data: () => ({ html: null, pages: [], last: null, loading: true, error: '' }),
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
    canWrite() {
      return accessLevel(this.project) >= ACCESS.DEVELOPER;
    },
    rawBase() {
      return wikiRaw(this.project);
    },
    // A missing page (home in an empty wiki) is created with its own title, path included.
    newUrl() {
      const title = this.html === null ? this.slug.replace(/-/g, ' ') : '';
      return { path: projectUrl(this.project, '/-/wikis/-/new'), query: title ? { title } : {} };
    },
  },
  watch: {
    $route: { handler: 'load', immediate: true },
  },
  methods: {
    url(suffix) {
      return wikiUrl(this.project, this.slug, suffix);
    },
    async load() {
      this.loading = true;
      this.error = '';
      document.title = `${this.title} · Wiki · ${this.project.name_with_namespace || this.project.path_with_namespace} · gitrs`;
      const history = `/-/projects/${this.project.id}/wikis/${encodeURIComponent(this.slug)}/history`;
      try {
        const [page, pages, commits] = await Promise.all([
          api.get(wikiApi(this.project, this.slug), { render_html: 1, version: this.version || undefined }).catch((e) => {
            if (e.status === 404) return null;
            throw e;
          }),
          api.get(wikiApi(this.project)),
          api.get(history).catch(() => []),
        ]);
        this.html = page ? page.content : null;
        this.pages = pages.map((p) => p.slug);
        this.last = (this.version ? commits.find((c) => c.id.startsWith(this.version)) : commits[0]) || null;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async remove() {
      if (!(await confirmAction({ title: 'Delete page', body: `Delete the page "${this.title}"? Its history stays in the wiki repository.`, ok: 'Delete page' }))) return;
      try {
        await api.del(wikiApi(this.project, this.slug));
        this.$router.push(wikiUrl(this.project, '-/pages')).catch(() => {});
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
