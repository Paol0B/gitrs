<template>
  <div :class="{ page: !project }">
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="!snippet" size="md" class="gl-my-5" />
    <template v-else>
      <page-header :title="snippet.title">
        <template #description>
          <span class="gl-inline-flex gl-items-center gl-gap-1"><gl-icon :name="visibility.icon" :size="14" />{{ visibility.text }}</span>
          · ${{ snippet.id }} · created <time-ago :date="snippet.created_at" /><template v-if="snippet.author"> by <user-link :user="snippet.author" :size="16" /></template>
          <template v-if="snippet.updated_at !== snippet.created_at"> · updated <time-ago :date="snippet.updated_at" /></template>
        </template>
        <template v-if="canEdit" #actions>
          <gl-button icon="pencil" :to="url('/edit')">Edit</gl-button>
          <gl-button variant="danger" category="secondary" :loading="deleting" @click="remove">Delete</gl-button>
        </template>
      </page-header>
      <markdown-view v-if="snippet.description" :text="snippet.description" :project-path="projectPath" class="gl-mb-5" />
      <div v-for="f in files" :key="f.path" class="app-card gl-mb-4">
        <div class="app-card-header gl-flex-wrap gl-font-normal">
          <file-icon :name="f.path" />
          <span class="gl-break-all gl-font-bold">{{ f.path }}</span>
          <div class="gl-grow"></div>
          <gl-button v-if="f.markdown && f.text !== null" size="small" @click="toggleSource(f)">{{ f.source ? 'Display rendered file' : 'Display source' }}</gl-button>
          <gl-clipboard-button v-if="f.text !== null" :text="f.text" :title="`Copy ${f.path}`" size="small" />
          <gl-button size="small" :href="f.raw" target="_blank" rel="noopener noreferrer">Raw</gl-button>
        </div>
        <p v-if="f.error" class="gl-m-0 gl-p-4 gl-text-danger">{{ f.error }}</p>
        <gl-loading-icon v-else-if="f.text === null" size="sm" class="gl-my-4" />
        <div v-else-if="f.markdown && !f.source" class="gl-p-5">
          <markdown-view :text="f.text" :project-path="projectPath" />
        </div>
        <div v-else class="code-view hljs">
          <div class="line-numbers" aria-hidden="true">
            <span v-for="n in lineCount(f.text)" :key="n" class="gl-text-subtle">{{ n }}</span>
          </div>
          <safe-html v-if="f.html !== null" tag="pre" :html="f.html" />
          <pre v-else>{{ f.text }}</pre>
        </div>
      </div>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlClipboardButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import FileIcon from '../../components/FileIcon.vue';
import { api, apiUrl } from '../../api';
import { confirmAction } from '../../confirm';
import MarkdownView from '../../components/MarkdownView.vue';
import PageHeader from '../../components/PageHeader.vue';
import SafeHtml from '../../components/SafeHtml.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { highlight } from '../../highlight';
import { session } from '../../session';
import { snippetApi, snippetFileApi, snippetUrl } from '../../snippets';
import { accessLevel, ACCESS, isMarkdown, visibilityOf } from '../../utils';

// A snippet (personal, or of `project`): each file highlighted, Markdown files rendered.
export default {
  name: 'SnippetShow',
  components: { FileIcon, GlAlert, GlButton, GlClipboardButton, GlIcon, GlLoadingIcon, MarkdownView, PageHeader, SafeHtml, TimeAgo, UserLink },
  props: { project: { type: Object, default: null } },
  data: () => ({ snippet: null, files: [], error: '', deleting: false }),
  computed: {
    visibility() {
      return visibilityOf(this.snippet);
    },
    projectPath() {
      return this.project ? this.project.path_with_namespace : null;
    },
    // The author, a project's Maintainers, administrators.
    canEdit() {
      const u = session.user;
      if (!u) return false;
      return u.is_admin || (this.snippet.author && this.snippet.author.id === u.id) || Boolean(this.project && accessLevel(this.project) >= ACCESS.MAINTAINER);
    },
  },
  watch: {
    '$route.params.id': { handler: 'load', immediate: true },
  },
  methods: {
    url(suffix) {
      return snippetUrl(this.project, this.$route.params.id, suffix);
    },
    lineCount(text) {
      const n = text.split('\n').length;
      return text.endsWith('\n') ? n - 1 : n;
    },
    async toggleSource(f) {
      f.source = !f.source;
      if (f.source && f.html === null) f.html = await highlight(f.text, f.path).catch(() => null);
    },
    async load() {
      const id = this.$route.params.id;
      this.snippet = null;
      this.error = '';
      try {
        this.snippet = await api.get(snippetApi(this.project, id));
        document.title = `${this.snippet.title} · Snippets · gitrs`;
        this.files = this.snippet.files.map((f) => {
          const path = snippetFileApi(this.project, id, f.path);
          return { path: f.path, raw: apiUrl(path), markdown: isMarkdown(f.path), source: false, text: null, html: null, error: '', api: path };
        });
        await Promise.all(this.files.map(async (f) => {
          try {
            f.text = await api.text(f.api);
            if (!f.markdown) f.html = await highlight(f.text, f.path).catch(() => null);
          } catch (e) {
            f.error = e.message;
          }
        }));
      } catch (e) {
        this.error = e.status === 404 ? 'Snippet not found.' : e.message;
      }
    },
    async remove() {
      if (!(await confirmAction({ title: 'Delete snippet', body: `Delete the snippet "${this.snippet.title}" and its files? This cannot be undone.`, ok: 'Delete snippet' }))) return;
      this.deleting = true;
      try {
        await api.del(snippetApi(this.project, this.snippet.id));
        this.$router.push(snippetUrl(this.project)).catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.deleting = false;
      }
    },
  },
};
</script>
