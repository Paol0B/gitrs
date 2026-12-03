<template>
  <div>
    <h1 class="gl-mb-4 gl-mt-0 gl-text-size-h1">{{ isNew ? 'New file' : 'Edit file' }}</h1>
    <gl-alert v-if="loadError" variant="danger" :dismissible="false">{{ loadError }}</gl-alert>
    <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
    <gl-form v-else @submit.prevent="submit">
      <gl-alert v-if="error" :variant="conflict ? 'warning' : 'danger'" :title="conflict ? 'Someone changed this file' : null" class="gl-mb-4" @dismiss="error = ''">
        {{ error }}
        <template v-if="conflict">
          Copy your changes, then <router-link :to="editUrl">reload the latest version</router-link> and apply them again.
        </template>
      </gl-alert>

      <div class="app-card">
        <div class="app-card-header gl-flex-wrap gl-font-normal">
          <span class="gl-font-monospace gl-text-subtle">{{ refName }} /</span>
          <gl-form-input
            v-model="filePath"
            class="gl-min-w-0 gl-max-w-48 gl-grow gl-font-monospace"
            placeholder="File name (dir/name creates directories)"
            aria-label="File path"
            required
          />
          <div class="gl-grow"></div>
          <template v-if="markdown">
            <gl-button size="small" category="tertiary" :selected="!preview" @click="preview = false">Write</gl-button>
            <gl-button size="small" category="tertiary" :selected="preview" @click="preview = true">Preview</gl-button>
          </template>
        </div>
        <div v-if="preview" class="gl-min-h-20 gl-p-5">
          <markdown-view :text="content" :project-path="project.path_with_namespace" />
        </div>
        <code-editor v-else ref="editor" v-model="content" :path="filePath" class="!gl-rounded-t-none !gl-border-0" />
      </div>

      <commit-target v-model="target" class="gl-mt-5 gl-max-w-limited" :project="project" :ref-name="refName" :empty="emptyRepo" />
      <div class="gl-flex gl-gap-3">
        <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!canSubmit">Commit changes</gl-button>
        <gl-button :to="cancelUrl">Cancel</gl-button>
      </div>
    </gl-form>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormInput, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import CodeEditor from '../../components/CodeEditor.vue';
import CommitTarget from '../../components/CommitTarget.vue';
import MarkdownView from '../../components/MarkdownView.vue';
import { splitRefPath } from '../../refs';
import { afterCommit, commitActions } from '../../repo';
import { base64Bytes, fileApi, isBinary, isMarkdown, MAX_RENDER, projectUrl, refUrl, utf8 } from '../../utils';

const CONFLICT = 'You are attempting to update a file that has changed since you started editing it.';

// /-/new/:ref/:dir* and /-/edit/:ref/:path*: a file editor that commits through the commits API.
export default {
  name: 'ProjectFileEditor',
  components: { CodeEditor, CommitTarget, GlAlert, GlButton, GlForm, GlFormInput, GlLoadingIcon, MarkdownView },
  props: { project: { type: Object, required: true } },
  data: () => ({
    refName: '', dir: '', origPath: '', filePath: '', content: '', original: '', lastCommitId: null,
    target: { message: '', branch: '', newBranch: false, mr: true },
    preview: false, loading: true, loadError: '', error: '', conflict: false, saving: false,
  }),
  computed: {
    isNew() {
      return this.$route.path.includes('/-/new/');
    },
    emptyRepo() {
      return Boolean(this.project.empty_repo);
    },
    markdown() {
      return isMarkdown(this.filePath);
    },
    cleanPath() {
      return this.filePath.trim().replace(/^\/+|\/+$/g, '').replace(/\/{2,}/g, '/');
    },
    defaultMessage() {
      const name = this.cleanPath.split('/').pop() || 'file';
      return this.isNew ? `Add ${name}` : `Update ${name}`;
    },
    canSubmit() {
      return Boolean(this.cleanPath && this.target.message.trim() && this.target.branch)
        && (this.isNew || this.content !== this.original || this.cleanPath !== this.origPath);
    },
    editUrl() {
      return refUrl(this.project, 'edit', this.refName, this.origPath);
    },
    cancelUrl() {
      if (this.isNew) return this.emptyRepo ? projectUrl(this.project) : refUrl(this.project, 'tree', this.refName, this.dir);
      return refUrl(this.project, 'blob', this.refName, this.origPath);
    },
  },
  watch: {
    defaultMessage(m, old) {
      if (!this.target.message || this.target.message === old) this.target = { ...this.target, message: m };
    },
    '$route.params.refpath': { handler: 'load', immediate: true },
  },
  methods: {
    async load() {
      this.loading = true;
      this.loadError = '';
      try {
        const { ref, path } = this.emptyRepo
          ? { ref: this.$route.params.refpath.split('/')[0] || this.project.default_branch || 'main', path: '' }
          : await splitRefPath(this.project, this.$route.params.refpath);
        this.refName = ref;
        if (this.isNew) {
          this.dir = path;
          this.filePath = path ? `${path}/` : '';
        } else {
          const file = await api.get(fileApi(this.project, path), { ref });
          const bytes = base64Bytes(file.content);
          if (file.size > MAX_RENDER || isBinary(bytes)) throw new Error('This file is binary or too large to edit in the browser. Replace it with an upload instead.');
          this.content = utf8(bytes);
          this.original = this.content;
          this.origPath = path;
          this.filePath = path;
          this.lastCommitId = file.last_commit_id || file.commit_id || null;
        }
        this.target = { ...this.target, message: this.defaultMessage, branch: this.target.branch || ref };
      } catch (e) {
        this.loadError = e.status === 404 ? 'File not found.' : e.message;
      } finally {
        this.loading = false;
      }
      this.$nextTick(() => this.$refs.editor && !this.isNew && this.$refs.editor.focus());
    },
    async submit() {
      this.saving = true;
      this.error = '';
      this.conflict = false;
      const path = this.cleanPath;
      let action;
      if (this.isNew) action = { action: 'create', file_path: path, content: this.content };
      else if (path !== this.origPath) action = { action: 'move', file_path: path, previous_path: this.origPath, content: this.content };
      else action = { action: 'update', file_path: path, content: this.content };
      if (!this.isNew && this.lastCommitId) action.last_commit_id = this.lastCommitId;
      try {
        await commitActions(this.project, this.refName, this.target, [action]);
        this.$router.push(afterCommit(this.project, this.refName, this.target, (b) => refUrl(this.project, 'blob', b, path))).catch(() => {});
      } catch (e) {
        this.conflict = e.message.includes(CONFLICT.slice(0, 40));
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
