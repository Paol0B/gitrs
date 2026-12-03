<template>
  <div>
    <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3">
      <ref-selector v-if="ref" :value="ref" :project="project" @input="switchRef" />
      <path-breadcrumb v-if="ref" :project="project" :ref-name="ref" :path="path" class="gl-grow" />
    </div>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="!file" size="md" class="gl-my-5" />
    <div v-else class="app-card">
      <div class="app-card-header gl-flex-wrap gl-font-normal">
        <gl-icon name="document" />
        <span class="gl-font-bold">{{ file.file_name }}</span>
        <span class="gl-text-sm gl-text-subtle">{{ size }}</span>
        <div class="gl-grow"></div>
        <gl-button v-if="markdown && text !== null" size="small" @click="showSource = !showSource">
          {{ showSource ? 'Display rendered file' : 'Display source' }}
        </gl-button>
        <template v-if="canWrite">
          <gl-button v-if="text !== null && !tooLarge" size="small" icon="pencil" :to="url('edit')">Edit</gl-button>
          <gl-button size="small" @click="replaceOpen = true">Replace</gl-button>
          <gl-button size="small" variant="danger" category="secondary" @click="deleteOpen = true">Delete</gl-button>
        </template>
        <gl-button size="small" :to="url('blame')">Blame</gl-button>
        <gl-button size="small" :to="url('commits')">History</gl-button>
        <gl-button size="small" :to="permalink">Permalink</gl-button>
        <gl-button size="small" :href="rawUrl" target="_blank" rel="noopener">Open raw</gl-button>
        <gl-button size="small" icon="download" :href="rawUrl" :download="file.file_name" aria-label="Download" title="Download" />
      </div>

      <div v-if="tooLarge" class="gl-p-6 gl-text-center">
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
    <template v-if="canWrite && file">
      <repo-action-modal v-model="replaceOpen" mode="replace" :project="project" :ref-name="ref" :path="path" />
      <repo-action-modal v-model="deleteOpen" mode="delete" :project="project" :ref-name="ref" :path="path" />
    </template>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api, apiUrl } from '../../api';
import MarkdownView from '../../components/MarkdownView.vue';
import PathBreadcrumb from '../../components/PathBreadcrumb.vue';
import RefSelector from '../../components/RefSelector.vue';
import RepoActionModal from '../../components/RepoActionModal.vue';
import SafeHtml from '../../components/SafeHtml.vue';
import { highlight } from '../../highlight';
import { refNames, splitRefPath } from '../../refs';
import { accessLevel, ACCESS, base64Bytes, fileApi, formatSize, imageType, isBinary, isMarkdown, MAX_RENDER, refUrl, projectUrl, utf8 } from '../../utils';

export default {
  name: 'ProjectBlob',
  components: { GlAlert, GlButton, GlIcon, GlLoadingIcon, MarkdownView, PathBreadcrumb, RefSelector, RepoActionModal, SafeHtml },
  props: { project: { type: Object, required: true } },
  data: () => ({
    ref: '', path: '', file: null, text: null, image: null, highlighted: null, showSource: false, error: '',
    isBranch: false, replaceOpen: false, deleteOpen: false,
  }),
  computed: {
    canWrite() {
      return this.isBranch && accessLevel(this.project) >= ACCESS.DEVELOPER;
    },
    size() {
      return formatSize(this.file.size);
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
    permalink() {
      return refUrl(this.project, 'blob', this.file.commit_id || this.ref, this.path);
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
    selectLine(n) {
      this.$router.replace({ hash: `#L${n}` }).catch(() => {});
    },
    async load() {
      this.file = null;
      this.text = null;
      this.image = null;
      this.highlighted = null;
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
        const file = await api.get(fileApi(this.project, path), { ref });
        if (stale()) return;
        if (file.size <= MAX_RENDER) {
          const bytes = base64Bytes(file.content);
          const mime = imageType(path);
          if (mime) this.image = `data:${mime};base64,${file.content}`;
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
    scrollToLine() {
      if (!this.$route.hash) return;
      this.$nextTick(() => document.getElementById(this.$route.hash.slice(1))?.scrollIntoView({ block: 'center' }));
    },
  },
};
</script>
