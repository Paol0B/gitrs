<template>
  <div>
    <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3">
      <ref-selector :value="refName" :project="project" toggle-class="gl-font-monospace" @input="switchRef" />
      <path-breadcrumb :project="project" :ref-name="refName" :path="path" class="gl-min-w-0 gl-grow" />
      <gl-disclosure-dropdown
        v-if="canWrite"
        :items="addItems"
        icon="plus"
        toggle-text="Add to this repository"
        text-sr-only
        placement="bottom-end"
      />
      <gl-button @click="findOpen = true">Find file</gl-button>
      <gl-disclosure-dropdown :items="downloads" toggle-text="Code" variant="confirm" placement="bottom-end" fluid-width>
        <template #header>
          <div class="gl-w-34 gl-border-b-1 gl-border-b-solid gl-border-default gl-p-4">
            <label for="clone-https" class="gl-mb-2 gl-block gl-font-bold">Clone with HTTPS</label>
            <gl-form-input-group id="clone-https" :value="clone" readonly select-on-click>
              <template #append><gl-clipboard-button :text="clone" title="Copy URL" /></template>
            </gl-form-input-group>
          </div>
        </template>
      </gl-disclosure-dropdown>
    </div>

    <gl-alert v-if="error" variant="danger" :dismissible="false" class="gl-mb-4">{{ error }}</gl-alert>

    <div v-if="lastCommit" class="app-card gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-px-4 gl-py-3">
      <commit-author :commit="lastCommit" :size="32" :show-name="false" />
      <div class="gl-min-w-0 gl-grow">
        <router-link :to="commitUrl" class="gl-block gl-truncate gl-font-bold gl-text-default">{{ lastCommit.title }}</router-link>
        <div class="gl-text-sm gl-text-subtle">
          <router-link v-if="lastCommit.author" :to="`/${lastCommit.author.username}`" class="gl-font-bold gl-text-default">{{ lastCommit.author_name }}</router-link>
          <span v-else class="gl-font-bold">{{ lastCommit.author_name }}</span> authored <time-ago :date="lastCommit.authored_date" />
          <template v-if="lastCommit.committer_name && lastCommit.committer_name !== lastCommit.author_name">
            · <router-link v-if="lastCommit.committer" :to="`/${lastCommit.committer.username}`" class="gl-font-bold gl-text-default">{{ lastCommit.committer_name }}</router-link>
            <span v-else class="gl-font-bold">{{ lastCommit.committer_name }}</span> committed <time-ago :date="lastCommit.committed_date" />
          </template>
        </div>
      </div>
      <router-link v-if="pipeline" :to="pipelineUrl" :title="`Pipeline #${pipeline.id}: ${pipeline.status}`" :aria-label="`Pipeline ${pipeline.status}`">
        <gl-icon :name="ciStatus(pipeline.status).icon" :size="16" />
      </router-link>
      <span class="gl-inline-flex gl-items-center gl-rounded-base gl-border-1 gl-border-solid gl-border-default">
        <code class="gl-bg-transparent gl-px-2">{{ lastCommit.short_id }}</code>
        <gl-clipboard-button :text="lastCommit.id" title="Copy commit SHA" size="small" category="tertiary" />
      </span>
      <gl-button :to="historyUrl" icon="history">History</gl-button>
    </div>

    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <table v-else class="app-table">
      <thead>
        <tr><th scope="col">Name</th><th scope="col">Last commit</th><th scope="col" class="gl-text-right">Last update</th></tr>
      </thead>
      <tbody>
        <tr v-if="path">
          <td>
            <router-link :to="url('tree', parentPath)" class="gl-flex gl-items-center gl-gap-2" aria-label="Parent folder">
              <gl-icon name="folder-open" variant="subtle" />..
            </router-link>
          </td>
          <td></td>
          <td></td>
        </tr>
        <tr v-for="entry in sorted" :key="entry.id + entry.path">
          <td>
            <component :is="entry.type === 'commit' ? 'span' : 'router-link'" :to="entryUrl(entry)" class="gl-flex gl-items-center gl-gap-2 gl-text-default">
              <gl-icon :name="icon(entry)" variant="subtle" />
              <span>{{ entry.name }}</span>
              <span v-if="entry.type === 'commit'" class="gl-text-sm gl-text-subtle">@ {{ entry.id.slice(0, 8) }}</span>
            </component>
          </td>
          <td class="gl-max-w-0 gl-w-1/2">
            <router-link v-if="logs[entry.name]" :to="projectUrl(project, `/-/commit/${logs[entry.name].id}`)" class="gl-block gl-truncate gl-text-subtle">{{ logs[entry.name].title }}</router-link>
          </td>
          <td class="gl-whitespace-nowrap gl-text-right gl-text-subtle">
            <time-ago v-if="logs[entry.name]" :date="logs[entry.name].committed_date" />
          </td>
        </tr>
        <tr v-if="!sorted.length && !path">
          <td colspan="3" class="gl-text-subtle">This directory is empty.</td>
        </tr>
      </tbody>
    </table>
    <pager :info="pageInfo" />

    <div v-if="readme" class="app-card gl-mt-5">
      <div class="app-card-header">
        <gl-icon name="doc-text" />
        <router-link :to="url('blob', readme.path)">{{ readme.name }}</router-link>
      </div>
      <div class="gl-p-5">
        <markdown-view v-if="readme.markdown" :text="readme.text" :project-path="project.path_with_namespace" />
        <pre v-else class="gl-m-0 gl-whitespace-pre-wrap gl-border-0 gl-bg-transparent gl-p-0">{{ readme.text }}</pre>
      </div>
    </div>

    <find-file v-model="findOpen" :project="project" :ref-name="refName" />
    <repo-action-modal v-if="canWrite" v-model="uploadOpen" mode="upload" :project="project" :ref-name="refName" :dir="path" />
    <repo-action-modal v-if="canWrite" v-model="dirOpen" mode="dir" :project="project" :ref-name="refName" :dir="path" />
  </div>
</template>

<script>
import {
  GlAlert, GlButton, GlClipboardButton, GlDisclosureDropdown, GlFormInputGroup, GlIcon, GlLoadingIcon,
} from '@gitlab/ui';
import { api } from '../api';
import {
  accessLevel, ACCESS, archiveUrl, base64Bytes, ciStatus, cloneUrl, fileApi, isBinary, isMarkdown, MAX_RENDER, projectApi, projectUrl, refUrl, utf8,
} from '../utils';
import { refNames } from '../refs';
import CommitAuthor from './CommitAuthor.vue';
import FindFile from './FindFile.vue';
import MarkdownView from './MarkdownView.vue';
import Pager from './Pager.vue';
import PathBreadcrumb from './PathBreadcrumb.vue';
import RefSelector from './RefSelector.vue';
import RepoActionModal from './RepoActionModal.vue';
import TimeAgo from './TimeAgo.vue';

const typing = (el) => el && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));

// Directory listing of `path` at `refName`, with last commit, README, "Find file" (also on "t")
// and the Code dropdown. Emits "entries" with the listing.
export default {
  name: 'TreeBrowser',
  components: {
    CommitAuthor, FindFile, GlAlert, GlButton, GlClipboardButton, GlDisclosureDropdown, GlFormInputGroup, GlIcon, GlLoadingIcon,
    MarkdownView, Pager, PathBreadcrumb, RefSelector, RepoActionModal, TimeAgo,
  },
  props: {
    project: { type: Object, required: true },
    refName: { type: String, required: true },
    path: { type: String, default: '' },
  },
  data: () => ({
    entries: [], logs: {}, pageInfo: null, lastCommit: null, pipeline: null, readme: null, loading: false, error: '',
    findOpen: false, uploadOpen: false, dirOpen: false, isBranch: false,
  }),
  computed: {
    sorted() {
      const rank = { tree: 0, commit: 1, blob: 2 };
      return [...this.entries].sort((a, b) => rank[a.type] - rank[b.type] || a.name.localeCompare(b.name));
    },
    parentPath() {
      return this.path.split('/').slice(0, -1).join('/');
    },
    historyUrl() {
      return refUrl(this.project, 'commits', this.refName, this.path);
    },
    commitUrl() {
      return projectUrl(this.project, `/-/commit/${this.lastCommit.id}`);
    },
    pipelineUrl() {
      return projectUrl(this.project, `/-/pipelines/${this.pipeline.id}`);
    },
    clone() {
      return cloneUrl(this.project);
    },
    loadKey() {
      return [this.refName, this.path, this.$route.query.page || 1].join('\u0000');
    },
    // Web edits need Developer access and a branch (not a tag or commit).
    canWrite() {
      return this.isBranch && accessLevel(this.project) >= ACCESS.DEVELOPER;
    },
    addItems() {
      const q = { new: '1', ref: this.refName };
      return [
        {
          name: 'This directory',
          items: [
            { text: 'New file', to: refUrl(this.project, 'new', this.refName, this.path) },
            { text: 'Upload file', action: () => { this.uploadOpen = true; } },
            { text: 'New directory', action: () => { this.dirOpen = true; } },
          ],
        },
        {
          name: 'This repository',
          items: [
            { text: 'New branch', to: { path: projectUrl(this.project, '/-/branches'), query: q } },
            { text: 'New tag', to: { path: projectUrl(this.project, '/-/tags'), query: q } },
          ],
        },
      ];
    },
    downloads() {
      return [{ name: 'Download source code', items: ['zip', 'tar.gz', 'tar'].map((f) => ({ text: f, href: archiveUrl(this.project, this.refName, f) })) }];
    },
  },
  watch: {
    // Props, not $route: the parent resolves ref/path asynchronously.
    loadKey: { handler: 'load', immediate: true },
  },
  mounted() {
    document.addEventListener('keydown', this.shortcut);
  },
  beforeDestroy() {
    document.removeEventListener('keydown', this.shortcut);
  },
  methods: {
    ciStatus,
    projectUrl,
    shortcut(e) {
      if (e.key === 't' && !e.ctrlKey && !e.metaKey && !e.altKey && !typing(e.target) && !document.querySelector('.modal.show')) {
        e.preventDefault();
        this.findOpen = true;
      }
    },
    url(kind, path) {
      return refUrl(this.project, kind, this.refName, path);
    },
    entryUrl(entry) {
      return entry.type === 'commit' ? null : this.url(entry.type === 'tree' ? 'tree' : 'blob', entry.path);
    },
    icon(entry) {
      return { tree: 'folder', blob: 'document', commit: 'git' }[entry.type] || 'document';
    },
    switchRef(ref) {
      this.$router.push(refUrl(this.project, 'tree', ref, this.path)).catch(() => {});
    },
    async load() {
      this.loading = true;
      this.error = '';
      this.readme = null;
      const page = this.$route.query.page || 1;
      const key = this.loadKey;
      try {
        const [tree, commits] = await Promise.all([
          api.page(projectApi(this.project, '/repository/tree'), { ref: this.refName, path: this.path, page, per_page: 100 }),
          api.get(projectApi(this.project, '/repository/commits'), { ref_name: this.refName, path: this.path, per_page: 1 }),
        ]);
        if (key !== this.loadKey) return; // a newer navigation won
        this.entries = tree.items;
        this.pageInfo = tree;
        this.lastCommit = commits[0] || null;
        this.$emit('entries', tree.items);
        refNames(this.project).then((r) => {
          this.isBranch = r.branches.includes(this.refName);
        }).catch(() => {});
        this.loadReadme();
        this.loadPipeline();
        this.loadLogs(key);
      } catch (e) {
        this.entries = [];
        this.error = e.status === 404 ? 'This path does not exist at this ref.' : e.message;
      } finally {
        this.loading = false;
      }
    },
    // Last commit per entry, after the listing: it can take up to a couple of seconds.
    async loadLogs(key) {
      this.logs = {};
      try {
        const rows = await api.get(`/-/projects/${this.project.id}/logs_tree`, { ref: this.refName, path: this.path });
        if (key === this.loadKey) this.logs = Object.freeze(Object.fromEntries(rows.filter((r) => r.commit).map((r) => [r.file_name, r.commit])));
      } catch {
        // the column stays empty
      }
    },
    async loadPipeline() {
      this.pipeline = null;
      if (!this.lastCommit) return;
      try {
        const c = await api.get(projectApi(this.project, `/repository/commits/${this.lastCommit.id}`));
        this.pipeline = c.last_pipeline || null;
      } catch {
        // status icon is optional
      }
    },
    async loadReadme() {
      const candidates = this.entries.filter((e) => e.type === 'blob' && /^readme(\.(md|markdown|txt|rst))?$/i.test(e.name));
      const entry = candidates.find((e) => isMarkdown(e.name)) || candidates[0];
      if (!entry) return;
      try {
        const file = await api.get(fileApi(this.project, entry.path), { ref: this.refName });
        if (file.size > MAX_RENDER) return;
        const bytes = base64Bytes(file.content);
        if (isBinary(bytes)) return;
        this.readme = { name: entry.name, path: entry.path, text: utf8(bytes), markdown: isMarkdown(entry.name) };
      } catch {
        // README is optional
      }
    },
  },
};
</script>
