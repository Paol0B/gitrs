<template>
  <div>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="!commit" size="md" class="gl-my-5" />
    <template v-else>
      <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-pb-4">
        <span>Commit <code>{{ commit.short_id }}</code></span>
        <gl-clipboard-button :text="commit.id" title="Copy commit SHA" size="small" category="tertiary" />
        <span class="gl-text-subtle">authored <time-ago :date="commit.authored_date" /> by {{ commit.author_name }}</span>
        <div class="gl-grow"></div>
        <status-badge v-if="commit.last_pipeline" :status="commit.last_pipeline.status" :to="url(`/-/pipelines/${commit.last_pipeline.id}`)" />
        <gl-button :to="url(`/-/tree/${commit.id}`)" icon="folder-open">Browse files</gl-button>
      </div>
      <h1 class="gl-mb-2 gl-mt-0 gl-text-size-h1">{{ commit.title }}</h1>
      <pre v-if="body" class="gl-mb-4 gl-whitespace-pre-wrap">{{ body }}</pre>
      <p class="gl-text-subtle">
        <template v-if="commit.parent_ids && commit.parent_ids.length">
          {{ commit.parent_ids.length > 1 ? 'Parents' : 'Parent' }}
          <router-link v-for="p in commit.parent_ids" :key="p" :to="url(`/-/commit/${p}`)" class="gl-mr-2 gl-font-monospace">{{ p.slice(0, 8) }}</router-link>
        </template>
        <span v-if="commit.stats">· {{ diffs.length }} changed files with <span class="gl-text-success">{{ commit.stats.additions }} additions</span> and <span class="gl-text-danger">{{ commit.stats.deletions }} deletions</span></span>
      </p>

      <diff-file
        v-for="file in diffs"
        :key="file.new_path + file.old_path"
        :file="file"
        :project="project"
        :view-url="file.deleted_file ? null : blobUrl(file.new_path)"
        :can-comment="canComment"
        :submit-comment="(lines, body) => addComment(file, lines, body)"
      />

      <h2 class="gl-mt-6 gl-text-size-h2">Comments ({{ comments.length }})</h2>
      <div v-for="(c, i) in comments" :key="i" class="gl-border-b-1 gl-border-b-solid gl-border-default">
        <div v-if="c.path" class="gl-pt-3 gl-text-sm gl-text-subtle">
          on <code>{{ c.path }}</code><template v-if="c.line"> line {{ c.line }}</template>
        </div>
        <note-item :note="{ id: i, body: c.note, author: c.author, created_at: c.created_at }" :project="project" />
      </div>
      <div v-if="canComment" class="gl-mt-4">
        <markdown-editor v-model="draft" :project="project" @submit="addComment(null, null, draft)" />
        <gl-button class="gl-mt-2" variant="confirm" :loading="posting" :disabled="!draft.trim()" @click="addComment(null, null, draft)">Comment</gl-button>
        <p v-if="commentError" class="gl-mt-2 gl-text-danger">{{ commentError }}</p>
      </div>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlClipboardButton, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import DiffFile from '../../components/DiffFile.vue';
import MarkdownEditor from '../../components/MarkdownEditor.vue';
import NoteItem from '../../components/NoteItem.vue';
import StatusBadge from '../../components/StatusBadge.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { accessLevel, ACCESS, canParticipate, projectApi, projectUrl, refUrl } from '../../utils';

export default {
  name: 'ProjectCommit',
  components: { DiffFile, GlAlert, GlButton, GlClipboardButton, GlLoadingIcon, MarkdownEditor, NoteItem, StatusBadge, TimeAgo },
  props: { project: { type: Object, required: true } },
  data: () => ({ commit: null, diffs: [], comments: [], draft: '', posting: false, error: '', commentError: '' }),
  computed: {
    sha() {
      return this.$route.params.sha;
    },
    base() {
      return projectApi(this.project, `/repository/commits/${encodeURIComponent(this.sha)}`);
    },
    body() {
      return (this.commit.message || '').split('\n').slice(1).join('\n').trim();
    },
    canComment() {
      return canParticipate(this.project) && (this.project.visibility !== 'private' || accessLevel(this.project) >= ACCESS.REPORTER);
    },
  },
  watch: {
    sha: { handler: 'load', immediate: true },
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    blobUrl(path) {
      return refUrl(this.project, 'blob', this.commit.id, path);
    },
    async load() {
      this.commit = null;
      this.error = '';
      try {
        const [commit, diffs] = await Promise.all([api.get(this.base), api.all(`${this.base}/diff`)]);
        this.diffs = Object.freeze(diffs);
        this.commit = commit;
        await this.loadComments();
      } catch (e) {
        this.error = e.status === 404 ? 'Commit not found.' : e.message;
      }
    },
    async loadComments() {
      this.comments = await api.all(`${this.base}/comments`);
    },
    // Line comments pass the diff file and {old_line, new_line}; general comments pass nulls.
    async addComment(file, lines, body) {
      const payload = { note: body };
      if (file) {
        const isOld = lines.new_line === null;
        Object.assign(payload, {
          path: isOld ? file.old_path : file.new_path,
          line: isOld ? lines.old_line : lines.new_line,
          line_type: isOld ? 'old' : 'new',
        });
      }
      this.posting = true;
      this.commentError = '';
      try {
        await api.post(`${this.base}/comments`, payload);
        if (!file) this.draft = '';
        await this.loadComments();
      } catch (e) {
        if (file) throw e;
        this.commentError = e.message;
      } finally {
        this.posting = false;
      }
    },
  },
};
</script>
