<template>
  <div>
    <page-header :title="slug ? `Edit ${title}` : 'New page'" />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <gl-form v-else @submit.prevent="save">
      <gl-form-group label="Title" label-for="wiki-title" description="A “/” in the title makes a sub-page, e.g. docs/Setup.">
        <gl-form-input id="wiki-title" v-model="form.title" required :autofocus="!slug" />
      </gl-form-group>
      <gl-form-group label="Content">
        <markdown-editor
          v-model="form.content"
          :project="project"
          :rows="18"
          label="Content"
          placeholder="Write the page in Markdown. Attach files with the paperclip, or by dropping or pasting them."
          upload-path="/wikis/attachments"
          :uploads-base="rawBase"
        />
      </gl-form-group>
      <gl-form-group label="Commit message (optional)" label-for="wiki-message">
        <gl-form-input id="wiki-message" v-model="form.message" :placeholder="defaultMessage" />
      </gl-form-group>
      <div class="gl-flex gl-gap-2">
        <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!form.title.trim()">{{ slug ? 'Save changes' : 'Create page' }}</gl-button>
        <gl-button :to="slug ? pageUrl(slug) : pageUrl('home')">Cancel</gl-button>
      </div>
    </gl-form>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import MarkdownEditor from '../../components/MarkdownEditor.vue';
import PageHeader from '../../components/PageHeader.vue';
import { wikiApi, wikiRaw, wikiSlug, wikiTitle, wikiUrl } from '../../wiki';

// New wiki page (/-/wikis/-/new?title=) or edit (/-/wikis/<slug>/edit). A changed title moves the page.
export default {
  name: 'ProjectWikiEdit',
  components: { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlLoadingIcon, MarkdownEditor, PageHeader },
  props: { project: { type: Object, required: true } },
  data() {
    return { form: { title: this.$route.query.title || '', content: '', message: '' }, loadedTitle: '', loading: Boolean(this.$route.params.slug), saving: false, error: '' };
  },
  computed: {
    slug() {
      return this.$route.params.slug || '';
    },
    title() {
      return wikiTitle(this.slug);
    },
    rawBase() {
      return wikiRaw(this.project);
    },
    defaultMessage() {
      const target = wikiSlug(this.form.title) || '…';
      return this.slug ? `Update ${target}` : `Create ${target}`;
    },
  },
  async created() {
    document.title = `${this.slug ? `Edit ${this.title}` : 'New page'} · Wiki · gitrs`;
    if (!this.slug) return;
    try {
      const page = await api.get(wikiApi(this.project, this.slug));
      // The title field shows the whole path.
      this.loadedTitle = this.slug.replace(/-/g, ' ');
      this.form = { title: this.loadedTitle, content: page.content || '', message: '' };
    } catch (e) {
      this.error = e.status === 404 ? 'This page does not exist.' : e.message;
    } finally {
      this.loading = false;
    }
  },
  methods: {
    pageUrl(slug) {
      return wikiUrl(this.project, slug);
    },
    async save() {
      this.saving = true;
      this.error = '';
      const body = { content: this.form.content };
      if (this.form.message.trim()) body.message = this.form.message.trim();
      try {
        let page;
        if (this.slug) {
          // Only an edited title moves the page (a slug with spaces, pushed with git, would not map back).
          if (this.form.title.trim() !== this.loadedTitle) body.title = this.form.title.trim();
          page = await api.put(wikiApi(this.project, this.slug), body);
        } else {
          page = await api.post(wikiApi(this.project), { ...body, title: this.form.title.trim(), format: 'markdown' });
        }
        this.$router.push(this.pageUrl(page.slug)).catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
