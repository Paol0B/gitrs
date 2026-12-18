<template>
  <div class="page">
    <h1 class="gl-mt-0 gl-text-size-h1">Search</h1>
    <p v-if="projectId" class="gl-text-subtle">
      In project <router-link v-if="project" :to="`/${project.path_with_namespace}`">{{ project.name_with_namespace || project.path_with_namespace }}</router-link>
      · <router-link :to="{ query: { search: query || undefined } }">Search everywhere</router-link>
    </p>
    <gl-form class="gl-mb-4 gl-flex gl-gap-3" @submit.prevent="submit">
      <gl-form-input v-model="term" type="search" :placeholder="placeholder" aria-label="Search" class="gl-grow" />
      <gl-button type="submit" variant="confirm">Search</gl-button>
    </gl-form>
    <template v-if="query">
      <nav-tabs :items="tabs" />
      <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
      <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
      <project-rows v-else-if="scope === 'projects'" :projects="results" empty="No projects match your search." />
      <empty-state v-else-if="!results.length" illustration="search" :title="`We couldn't find any ${scopeName} matching ${query}`" description="Try a different search term." />
      <template v-else-if="scope === 'blobs' || scope === 'wiki_blobs'">
        <div v-for="f in files" :key="f.path" class="app-card gl-mb-4">
          <div class="app-card-header">
            <file-icon :name="f.path" />
            <router-link :to="blobUrl(f)" class="gl-min-w-0 gl-truncate gl-font-bold">{{ f.path }}</router-link>
          </div>
          <div class="gl-overflow-x-auto">
            <table class="diff-table">
              <tr v-for="r in f.lines" :key="r.startline">
                <td class="diff-num"><router-link :to="{ path: blobUrl(f), hash: `#L${r.startline}` }">{{ r.startline }}</router-link></td>
                <td class="diff-code"><template v-for="(p, i) in highlight(r.data)"><mark v-if="p.m" :key="i">{{ p.t }}</mark><span v-else :key="i">{{ p.t }}</span></template></td>
              </tr>
            </table>
          </div>
        </div>
      </template>
      <commit-list v-else-if="scope === 'commits'" :commits="results" :project="project" />
      <ul v-else class="app-list">
        <li v-for="r in results" :key="r.id" class="gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3 last:gl-border-b-0">
          <router-link :to="localPath(r.web_url)" class="gl-font-bold">{{ r.title }}</router-link>
          <gl-badge v-if="r.state !== 'opened'" variant="neutral" class="gl-ml-2">{{ r.state }}</gl-badge>
          <div class="gl-text-sm gl-text-subtle">
            {{ r.references ? r.references.full : `${scope === 'issues' ? '#' : '!'}${r.iid}` }} · opened <time-ago :date="r.created_at" />
            <template v-if="r.author"> by <user-link :user="r.author" :size="16" /></template>
          </div>
        </li>
      </ul>
      <pager :info="pageInfo" />
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlForm, GlFormInput, GlLoadingIcon } from '@gitlab/ui';
import FileIcon from '../../components/FileIcon.vue';
import { api } from '../../api';
import { highlightParts, searchTerm } from '../../code';
import CommitList from '../../components/CommitList.vue';
import NavTabs from '../../components/NavTabs.vue';
import EmptyState from '../../components/EmptyState.vue';
import Pager from '../../components/Pager.vue';
import ProjectRows from '../../components/ProjectRows.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { encSegments, localPath, projectUrl, refUrl } from '../../utils';

// Code and commits only with a project, like GitLab without advanced search.
const SCOPES = [['projects', 'Projects'], ['issues', 'Issues'], ['merge_requests', 'Merge requests']];
const PROJECT_SCOPES = [['blobs', 'Code'], ['commits', 'Commits'], ['issues', 'Issues'], ['merge_requests', 'Merge requests'], ['wiki_blobs', 'Wiki']];

export default {
  name: 'Search',
  components: { FileIcon, CommitList, EmptyState, GlAlert, GlBadge, GlButton, GlForm, GlFormInput, GlLoadingIcon, NavTabs, Pager, ProjectRows, TimeAgo, UserLink },
  data() {
    return { term: this.$route.query.search || '', results: [], pageInfo: null, project: null, loading: false, error: '' };
  },
  computed: {
    query() {
      return this.$route.query.search || '';
    },
    projectId() {
      return this.$route.query.project_id || '';
    },
    scopes() {
      return this.projectId ? PROJECT_SCOPES : SCOPES;
    },
    scope() {
      return this.scopes.some(([s]) => s === this.$route.query.scope) ? this.$route.query.scope : this.scopes[0][0];
    },
    scopeName() {
      return { blobs: 'code', commits: 'commits', issues: 'issues', merge_requests: 'merge requests', wiki_blobs: 'wiki pages' }[this.scope];
    },
    placeholder() {
      return this.projectId ? 'Search code, commits, issues, merge requests or the wiki' : 'Search for projects, issues or merge requests';
    },
    tabs() {
      return this.scopes.map(([s, text]) => ({ text, to: { query: { ...this.$route.query, scope: s, page: undefined } }, active: this.scope === s }));
    },
    // One card per file; the API returns one entry per matching line.
    files() {
      const out = [];
      this.results.forEach((r) => {
        const last = out[out.length - 1];
        if (last && last.path === r.path) last.lines.push(r);
        else out.push({ path: r.path, ref: r.ref, lines: [r] });
      });
      return out;
    },
  },
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  methods: {
    localPath,
    highlight(text) {
      return highlightParts(text, searchTerm(this.query));
    },
    // Wiki results are `<slug>.md` in the wiki repository: link to the page.
    blobUrl(f) {
      if (this.scope === 'wiki_blobs') return projectUrl(this.project, `/-/wikis/${encSegments(f.path.replace(/\.md$/, ''))}`);
      return refUrl(this.project, 'blob', f.ref, f.path);
    },
    submit() {
      if (this.term.trim()) this.$router.push({ query: { ...this.$route.query, search: this.term.trim(), scope: this.scope, page: undefined } }).catch(() => {});
    },
    async load() {
      document.title = 'Search · gitrs';
      this.term = this.query;
      if (!this.query) return;
      this.loading = true;
      this.error = '';
      const key = this.$route.fullPath;
      try {
        if (this.projectId && String(this.project?.id) !== this.projectId) this.project = await api.get(`/projects/${encodeURIComponent(this.projectId)}`);
        const path = this.projectId ? `/projects/${this.project.id}/search` : '/search';
        const r = await api.page(path, { scope: this.scope, search: this.query, page: this.$route.query.page || 1, per_page: 20 });
        if (key !== this.$route.fullPath) return; // a newer search won
        this.results = r.items;
        this.pageInfo = r;
      } catch (e) {
        if (key !== this.$route.fullPath) return;
        this.error = e.status === 408 ? 'The search took too long. Try a longer term or narrow it with filename:, path: or extension:.' : e.message;
      } finally {
        if (key === this.$route.fullPath) this.loading = false;
      }
    },
  },
};
</script>
