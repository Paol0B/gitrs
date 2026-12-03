<template>
  <gl-modal
    :visible="value"
    :modal-id="`repo-action-${mode}`"
    :title="title"
    size="md"
    :action-primary="{ text: primaryText, attributes: { variant: mode === 'delete' ? 'danger' : 'confirm', loading: saving, disabled: !ready } }"
    :action-cancel="{ text: 'Cancel' }"
    @change="$emit('input', $event)"
    @primary.prevent="submit"
  >
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>

    <template v-if="mode === 'upload' || mode === 'replace'">
      <div
        class="drop-zone gl-mb-4"
        :class="{ over: dragging }"
        @dragover.prevent="dragging = true"
        @dragleave.prevent="dragging = false"
        @drop.prevent="drop"
      >
        <gl-icon name="upload" :size="24" />
        <span v-if="file"><strong>{{ file.name }}</strong> ({{ formatSize(file.size) }})</span>
        <span v-else>Drop a file here or</span>
        <gl-button size="small" @click="$refs.file.click()">{{ file ? 'Choose another file' : 'Choose a file' }}</gl-button>
        <span class="gl-text-sm">Maximum {{ formatSize(MAX_UPLOAD) }}.</span>
        <input ref="file" type="file" class="gl-hidden" @change="pick($event.target.files[0])" />
      </div>
    </template>
    <gl-form-group v-else-if="mode === 'dir'" label="Directory name" label-for="new-dir-name" :description="dir ? `Created in ${dir}/` : 'Created at the repository root'">
      <gl-form-input id="new-dir-name" v-model="dirName" autofocus />
    </gl-form-group>
    <p v-else-if="mode === 'delete'">
      Delete <code>{{ path }}</code> from <code>{{ refName }}</code>?
    </p>

    <commit-target v-if="value" v-model="target" :project="project" :ref-name="refName" :empty="empty" />
  </gl-modal>
</template>

<script>
import { GlAlert, GlButton, GlFormGroup, GlFormInput, GlIcon, GlModal } from '@gitlab/ui';
import { afterCommit, commitActions, fileToBase64, MAX_UPLOAD } from '../repo';
import { formatSize, refUrl } from '../utils';
import CommitTarget from './CommitTarget.vue';

// Upload a file (mode "upload", into `dir`), replace one ("replace", `path`), create a directory
// ("dir": <dir>/<name>/.gitkeep) or delete a file ("delete", `path`) with one commit.
export default {
  name: 'RepoActionModal',
  components: { CommitTarget, GlAlert, GlButton, GlFormGroup, GlFormInput, GlIcon, GlModal },
  props: {
    value: { type: Boolean, default: false },
    mode: { type: String, required: true },
    project: { type: Object, required: true },
    refName: { type: String, required: true },
    dir: { type: String, default: '' },
    path: { type: String, default: '' },
    empty: { type: Boolean, default: false },
  },
  data: () => ({ file: null, dirName: '', dragging: false, saving: false, error: '', target: {}, MAX_UPLOAD }),
  computed: {
    name() {
      return this.path.split('/').pop();
    },
    title() {
      return { upload: 'Upload new file', replace: `Replace ${this.name}`, dir: 'Create new directory', delete: `Delete ${this.name}` }[this.mode];
    },
    primaryText() {
      return { upload: 'Upload file', replace: 'Replace file', dir: 'Create directory', delete: 'Delete file' }[this.mode];
    },
    dirPath() {
      const n = this.dirName.trim().replace(/^\/+|\/+$/g, '');
      return n ? [this.dir, n].filter(Boolean).join('/') : '';
    },
    ready() {
      const what = { upload: this.file, replace: this.file, dir: this.dirPath, delete: true }[this.mode];
      return Boolean(what && this.target.message && this.target.message.trim() && this.target.branch);
    },
  },
  watch: {
    // Runs before the re-render that creates CommitTarget, so its async defaults are not overwritten.
    value(v) {
      if (v) this.reset();
    },
  },
  methods: {
    formatSize,
    reset() {
      this.file = null;
      this.dirName = '';
      this.error = '';
      this.target = { message: this.defaultMessage(), branch: this.refName, newBranch: false, mr: true };
    },
    defaultMessage(file) {
      if (this.mode === 'delete') return `Delete ${this.name}`;
      if (this.mode === 'replace') return `Replace ${this.name}`;
      if (this.mode === 'dir') return 'Add new directory';
      return file ? `Upload ${file.name}` : 'Upload new file';
    },
    pick(file) {
      if (!file) return;
      this.dragging = false;
      if (file.size > MAX_UPLOAD) {
        this.error = `${file.name} is ${formatSize(file.size)}; the limit is ${formatSize(MAX_UPLOAD)}.`;
        return;
      }
      this.error = '';
      this.file = file;
      if (this.mode === 'upload' && (!this.target.message || this.target.message === this.defaultMessage())) {
        this.target = { ...this.target, message: this.defaultMessage(file) };
      }
    },
    drop(e) {
      this.pick(e.dataTransfer.files[0]);
    },
    async actions() {
      if (this.mode === 'delete') return [{ action: 'delete', file_path: this.path }];
      if (this.mode === 'dir') return [{ action: 'create', file_path: `${this.dirPath}/.gitkeep`, content: '' }];
      const content = await fileToBase64(this.file);
      if (this.mode === 'replace') return [{ action: 'update', file_path: this.path, content, encoding: 'base64' }];
      return [{ action: 'create', file_path: [this.dir, this.file.name].filter(Boolean).join('/'), content, encoding: 'base64' }];
    },
    async submit() {
      if (!this.ready) return;
      this.saving = true;
      this.error = '';
      try {
        const actions = await this.actions();
        await commitActions(this.project, this.refName, this.target, actions);
        const dest = (b) => {
          if (this.mode === 'delete') return refUrl(this.project, 'tree', b, this.path.split('/').slice(0, -1).join('/'));
          if (this.mode === 'dir') return refUrl(this.project, 'tree', b, this.dirPath);
          return refUrl(this.project, 'blob', b, actions[0].file_path);
        };
        this.$emit('input', false);
        this.$emit('done');
        this.$router.push(afterCommit(this.project, this.refName, this.target, dest)).catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
