<template>
  <div class="file-page">
    <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3">
      <ref-selector v-if="ref" :value="ref" :project="project" @input="switchRef" />
      <path-breadcrumb v-if="ref" :project="project" :ref-name="ref" :path="path" class="gl-grow" />
    </div>
    <div v-if="lastCommit && !error" class="app-card gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-2 gl-px-4 gl-py-3 gl-text-sm md:gl-flex-nowrap">
      <commit-author :commit="lastCommit" :size="24" />
      <span class="gl-shrink-0 gl-text-subtle">authored <time-ago :date="lastCommit.authored_date" /></span>
      <router-link :to="commitUrl" class="gl-min-w-0 gl-grow gl-truncate gl-text-default">{{ lastCommit.title }}</router-link>
      <router-link :to="commitUrl" class="gl-shrink-0 gl-font-monospace">{{ lastCommit.short_id }}</router-link>
    </div>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="!file" size="md" class="gl-my-5" />
    <div v-else class="app-card file-card">
      <file-header :name="file.file_name" :size="size" :items="actions">
        <gl-badge v-if="lfs" variant="neutral" title="Stored with Git LFS">LFS</gl-badge>
        <div class="gl-grow"></div>
        <gl-button v-if="markdown && text !== null" size="small" @click="showSource = !showSource">
          {{ showSource ? 'Display rendered file' : 'Display source' }}
        </gl-button>
        <gl-button v-if="canWrite && text !== null && !tooLarge" size="small" icon="pencil" :to="url('edit')">Edit</gl-button>
      </file-header>
      <div v-if="codeOwners.length" class="gl-flex gl-flex-wrap gl-items-center gl-gap-2 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-2 gl-text-sm">
        <gl-icon name="users" :size="14" />
        <span class="gl-text-subtle">Code owners:</span>
        <template v-for="s in codeOwners">
          <span v-if="s.section !== DEFAULT_OWNERS_SECTION" :key="`section:${s.section}`" class="gl-font-bold">[{{ s.section }}]</span>
          <template v-for="o in s.owners">
            <router-link v-if="ownerUser(s, o)" :key="`${s.section}:${o}`" :to="`/${ownerUser(s, o).username}`">{{ o }}</router-link>
            <span v-else :key="`${s.section}:${o}`">{{ o }}</span>
          </template>
        </template>
      </div>

      <div ref="body" class="file-body" tabindex="0">
        <div v-if="lfs" class="gl-p-6 gl-text-center">
          <p>Stored with Git LFS ({{ size }}).</p>
          <gl-button :href="downloadUrl" :download="file.file_name" icon="download">Download</gl-button>
        </div>
        <div v-else-if="tooLarge" class="gl-p-6 gl-text-center">
          <p>The file is too large to display ({{ size }}).</p>
          <gl-button :href="rawUrl" :download="file.file_name" icon="download">Download</gl-button>
        </div>
        <div v-else-if="image" class="gl-p-5 gl-text-center">
          <img :src="image" :alt="file.file_name" class="gl-max-w-full" />
        </div>
        <div v-else-if="text === null" class="gl-p-6 gl-text-center">
          <p>This file is binary and cannot be displayed.</p>
          <gl-button :href="rawUrl" :download="file.file_name" icon="download">Download</gl-button>
        </div>
        <div v-else-if="markdown && !showSource" class="gl-p-5">
          <markdown-view :text="text" :project-path="project.path_with_namespace" />
        </div>
        <div v-else class="code-view hljs">
          <div class="line-numbers">
            <a v-for="n in lineCount" :id="`L${n}`" :key="n" :href="`#L${n}`" :class="{ hl: $route.hash === `#L${n}` }" @click.prevent="selectLine(n)">{{ n }}</a>
          </div>
          <safe-html v-if="highlighted !== null" tag="pre" :html="highlighted" />
          <pre v-else>{{ text }}</pre>
        </div>
      </div>
    </div>
    <template v-if="canWrite && file">
      <repo-action-modal v-model="replaceOpen" mode="replace" :project="project" :ref-name="ref" :path="path" />
      <repo-action-modal v-model="deleteOpen" mode="delete" :project="project" :ref-name="ref" :path="path" />
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api, apiUrl } from '../../api';
import { parseLfsPointer } from '../../code';
import CommitAuthor from '../../components/CommitAuthor.vue';
import FileHeader from '../../components/FileHeader.vue';
import MarkdownView from '../../components/MarkdownView.vue';
import PathBreadcrumb from '../../components/PathBreadcrumb.vue';
import RefSelector from '../../components/RefSelector.vue';
import RepoActionModal from '../../components/RepoActionModal.vue';
import SafeHtml from '../../components/SafeHtml.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { highlight } from '../../highlight';
import { refNames, splitRefPath } from '../../refs';
import { DEFAULT_OWNERS_SECTION } from '../../review';
import { accessLevel, ACCESS, base64Bytes, fileApi, formatSize, imageType, isBinary, isMarkdown, MAX_RENDER, projectApi, refUrl, projectUrl, utf8 } from '../../utils';

export default {
  name: 'ProjectBlob',
  components: { CommitAuthor, FileHeader, GlAlert, GlBadge, GlButton, GlIcon, GlLoadingIcon, MarkdownView, PathBreadcrumb, RefSelector, RepoActionModal, SafeHtml, TimeAgo },
  props: { project: { type: Object, required: true } },
  data: () => ({
    ref: '', path: '', file: null, lfs: null, lastCommit: null, text: null, image: null, highlighted: null, showSource: false, error: '',
    isBranch: false, replaceOpen: false, deleteOpen: false, codeOwners: [], DEFAULT_OWNERS_SECTION,
  }),
  computed: {
    canWrite() {
      return this.isBranch && accessLevel(this.project) >= ACCESS.DEVELOPER;
    },
    size() {
      return formatSize(this.lfs ? this.lfs.size : this.file.size);
    },
    tooLarge() {
      return this.file.size > MAX_RENDER;
    },
    markdown() {
      return isMarkdown(this.path);
    },
    lineCount() {
      if (this.text === null) return 0;
      const n = this.text.split('\n').length;
      return this.text.endsWith('\n') ? n - 1 : n;
    },
    rawUrl() {
      return apiUrl(fileApi(this.project, this.path, '/raw'), { ref: this.ref });
    },
    // LFS pointers download the stored content.
    downloadUrl() {
      return this.lfs ? apiUrl(fileApi(this.project, this.path, '/raw'), { ref: this.ref, lfs: true }) : this.rawUrl;
    },
    commitUrl() {
      return projectUrl(this.project, `/-/commit/${this.lastCommit.id}`);
    },
    permalink() {
      return refUrl(this.project, 'blob', this.file.commit_id || this.ref, this.path);
    },
    actions() {
      const groups = [
        { items: [
          { text: 'Blame', icon: 'doc-versions', to: this.url('blame') },
          { text: 'History', icon: 'history', to: this.url('commits') },
          { text: 'Permalink', icon: 'link', to: this.permalink },
        ] },
        { bordered: true, items: [
          { text: 'Open raw', icon: 'doc-code', href: this.rawUrl, extraAttrs: { target: '_blank', rel: 'noopener' } },
          { text: 'Download', icon: 'download', href: this.downloadUrl, extraAttrs: { download: this.file.file_name } },
        ] },
      ];
      if (this.canWrite) {
        groups.push({ bordered: true, items: [
          { text: 'Replace', icon: 'upload', action: () => { this.replaceOpen = true; } },
          { text: 'Delete', icon: 'remove', variant: 'danger', action: () => { this.deleteOpen = true; } },
        ] });
      }
      return groups;
    },
  },
  watch: {
    '$route.params.refpath': { handler: 'load', immediate: true },
    showSource(v) {
      if (v && this.highlighted === null) this.highlight();
    },
  },
  methods: {
    url(kind) {
      return refUrl(this.project, kind, this.ref, this.path);
    },
    switchRef(ref) {
      this.$router.push(refUrl(this.project, 'blob', ref, this.path)).catch(() => {});
    },
    ownerUser(section, owner) {
      return owner.startsWith('@') ? section.users.find((u) => `@${u.username}` === owner) : null;
    },
    selectLine(n) {
      this.$router.replace({ hash: `#L${n}` }).catch(() => {});
    },
    async load() {
      this.file = null;
      this.lfs = null;
      this.lastCommit = null;
      this.text = null;
      this.image = null;
      this.highlighted = null;
      this.codeOwners = [];
      this.error = '';
      const refpath = this.$route.params.refpath;
      const stale = () => refpath !== this.$route.params.refpath; // a newer navigation won
      try {
        const { ref, path } = await splitRefPath(this.project, refpath);
        if (stale()) return;
        this.ref = ref;
        this.path = path;
        refNames(this.project).then((r) => {
          this.isBranch = r.branches.includes(ref);
        }).catch(() => {});
        if (!path) {
          this.$router.replace(projectUrl(this.project, `/-/tree/${this.$route.params.refpath}`)).catch(() => {});
          return;
        }
        api.get(projectApi(this.project, '/repository/commits'), { ref_name: ref, path, per_page: 1 }).then((c) => {
          if (!stale()) this.lastCommit = c[0] || null;
        }).catch(() => {});
        api.get(`/-/projects/${this.project.id}/code_owners`, { ref, path }).then((r) => {
          if (!stale()) this.codeOwners = r.sections;
        }).catch(() => {});
        const file = await api.get(fileApi(this.project, path), { ref });
        if (stale()) return;
        if (file.size <= MAX_RENDER) {
          const bytes = base64Bytes(file.content);
          const mime = imageType(path);
          this.lfs = this.project.lfs_enabled && file.size < 1024 ? parseLfsPointer(utf8(bytes)) : null;
          if (this.lfs) this.text = null; // shown as a download, not as the pointer text
          else if (mime) this.image = `data:${mime};base64,${file.content}`;
          else if (!isBinary(bytes)) this.text = utf8(bytes);
        }
        this.file = file;
        if (this.text !== null && !(this.markdown && !this.showSource)) await this.highlight();
        this.scrollToLine();
      } catch (e) {
        this.error = e.status === 404 ? 'File not found.' : e.message;
      }
    },
    async highlight() {
      try {
        this.highlighted = await highlight(this.text, this.path);
      } catch {
        this.highlighted = null;
      }
    },
    // The file scrolls inside its card: focus it, so the keyboard scrolls the file and not the page.
    scrollToLine() {
      this.$nextTick(() => {
        this.$refs.body?.focus({ preventScroll: true });
        if (this.$route.hash) document.getElementById(this.$route.hash.slice(1))?.scrollIntoView({ block: 'center' });
      });
    },
  },
};
</script>
