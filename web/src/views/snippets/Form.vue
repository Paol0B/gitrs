<template>
  <div :class="{ page: !project }">
    <page-header :title="id ? 'Edit snippet' : 'New snippet'" />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <gl-form v-else @submit.prevent="save">
      <gl-form-group label="Title" label-for="sn-title">
        <gl-form-input id="sn-title" v-model="form.title" required :autofocus="!id" />
      </gl-form-group>
      <gl-form-group label="Description (optional)">
        <markdown-editor v-model="form.description" :project="project" :rows="4" label="Description" placeholder="What is this snippet for? Markdown is supported." />
      </gl-form-group>
      <h2 class="gl-heading-4">Files</h2>
      <div v-for="(f, i) in form.files" :key="f.key" class="app-card gl-mb-4">
        <div class="app-card-header gl-gap-3">
          <gl-form-input v-model="f.path" :aria-label="`Name of file ${i + 1}`" placeholder="File name with extension, for highlighting, e.g. main.rs" class="gl-grow" />
          <gl-button
            v-if="form.files.length > 1"
            icon="remove"
            category="tertiary"
            :aria-label="`Delete file ${f.path || i + 1}`"
            title="Delete file"
            @click="form.files.splice(i, 1)"
          />
        </div>
        <code-editor v-model="f.content" :path="f.path" :label="`Contents of ${f.path || `file ${i + 1}`}`" height="16rem" />
      </div>
      <div class="gl-mb-5 gl-flex gl-items-center gl-gap-3">
        <gl-button icon="plus" :disabled="form.files.length >= MAX_SNIPPET_FILES" @click="addFile">Add another file</gl-button>
        <span v-if="form.files.length >= MAX_SNIPPET_FILES" class="gl-text-sm gl-text-subtle">A snippet has at most {{ MAX_SNIPPET_FILES }} files.</span>
      </div>
      <gl-form-group label="Visibility level" :description="project ? 'Not more visible than the project.' : ''">
        <gl-form-radio-group v-model="form.visibility" :options="visibilities" />
      </gl-form-group>
      <p v-if="invalid" class="gl-text-danger">{{ invalid }}</p>
      <div class="gl-flex gl-gap-2">
        <gl-button type="submit" variant="confirm" :loading="saving" :disabled="Boolean(invalid)">{{ id ? 'Save changes' : 'Create snippet' }}</gl-button>
        <gl-button :to="id ? url(`/${id}`) : url()">Cancel</gl-button>
      </div>
    </gl-form>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormRadioGroup, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import CodeEditor from '../../components/CodeEditor.vue';
import MarkdownEditor from '../../components/MarkdownEditor.vue';
import PageHeader from '../../components/PageHeader.vue';
import { MAX_SNIPPET_FILES, snippetApi, snippetFileActions, snippetFileApi, snippetUrl } from '../../snippets';
import { VISIBILITY_LEVELS } from '../../utils';

const TEXTS = {
  private: 'Private: only you, and the project members for a project snippet',
  internal: 'Internal: any signed-in user',
  public: 'Public: anyone, without signing in',
};
let seq = 0;
const file = (path = '', content = '', original = null) => ({ key: (seq += 1), path, content, original });

// New snippet or edit (/-/snippets/new, /-/snippets/:id/edit, and the same under a project).
export default {
  name: 'SnippetForm',
  components: { CodeEditor, GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormRadioGroup, GlLoadingIcon, MarkdownEditor, PageHeader },
  props: { project: { type: Object, default: null } },
  data() {
    return {
      MAX_SNIPPET_FILES,
      form: { title: '', description: '', visibility: 'private', files: [file()] },
      before: [], loading: Boolean(this.$route.params.id), saving: false, error: '',
    };
  },
  computed: {
    id() {
      return this.$route.params.id || null;
    },
    visibilities() {
      const max = this.project ? VISIBILITY_LEVELS.indexOf(this.project.visibility) : VISIBILITY_LEVELS.length - 1;
      return VISIBILITY_LEVELS.map((v, i) => ({ value: v, text: TEXTS[v], disabled: i > max }));
    },
    invalid() {
      const names = this.form.files.map((f) => f.path.trim());
      if (names.some((n) => !n)) return 'Every file needs a name.';
      if (new Set(names).size !== names.length) return 'File names must be different.';
      return '';
    },
  },
  async created() {
    document.title = `${this.id ? 'Edit snippet' : 'New snippet'} · gitrs`;
    if (!this.id) return;
    try {
      const s = await api.get(snippetApi(this.project, this.id));
      this.before = await Promise.all(s.files.map(async (f) => ({ path: f.path, content: await api.text(snippetFileApi(this.project, this.id, f.path)) })));
      this.form = { title: s.title, description: s.description || '', visibility: s.visibility, files: this.before.map((f) => file(f.path, f.content, f.path)) };
    } catch (e) {
      this.error = e.status === 404 ? 'Snippet not found.' : e.message;
    } finally {
      this.loading = false;
    }
  },
  methods: {
    url(suffix) {
      return snippetUrl(this.project, null, suffix);
    },
    addFile() {
      this.form.files.push(file());
    },
    async save() {
      if (this.invalid) return;
      this.saving = true;
      this.error = '';
      const files = this.form.files.map((f) => ({ ...f, path: f.path.trim() }));
      const body = { title: this.form.title.trim(), description: this.form.description, visibility: this.form.visibility };
      try {
        let s;
        if (this.id) {
          const actions = snippetFileActions(this.before, files);
          s = await api.put(snippetApi(this.project, this.id), actions.length ? { ...body, files: actions } : body);
        } else {
          s = await api.post(snippetApi(this.project), { ...body, files: files.map((f) => ({ file_path: f.path, content: f.content })) });
        }
        this.$router.push(snippetUrl(this.project, s.id)).catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
