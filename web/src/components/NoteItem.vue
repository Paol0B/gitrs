<template>
  <div v-if="note.system" class="gl-flex gl-items-baseline gl-gap-2 gl-py-2 gl-pl-3 gl-text-sm gl-text-subtle">
    <gl-icon name="information-o" :size="14" class="gl-shrink-0" />
    <span>
      <router-link v-if="note.author" :to="`/${note.author.username}`" class="gl-font-bold gl-text-default">
        {{ note.author.name }}
      </router-link>
      {{ note.body }} · <time-ago :date="note.created_at" />
    </span>
  </div>
  <div v-else class="gl-flex gl-gap-3 gl-py-3">
    <user-link :user="note.author" :show-name="false" :size="32" class="gl-shrink-0 gl-self-start" />
    <div class="gl-min-w-0 gl-grow">
      <div class="gl-mb-2 gl-flex gl-flex-wrap gl-items-center gl-gap-2">
        <router-link v-if="note.author" :to="`/${note.author.username}`" class="gl-font-bold gl-text-default">
          {{ note.author.name }}
        </router-link>
        <span v-if="note.author" class="gl-text-subtle">@{{ note.author.username }}</span>
        <span class="gl-text-subtle">· <time-ago :date="note.created_at" /></span>
        <span v-if="note.updated_at && note.updated_at !== note.created_at" class="gl-text-sm gl-text-subtle">(edited)</span>
        <div class="gl-grow"></div>
        <template v-if="apiBase && mine && !editing">
          <gl-button icon="pencil" size="small" category="tertiary" aria-label="Edit comment" title="Edit" @click="startEdit" />
          <gl-button icon="remove" size="small" category="tertiary" aria-label="Delete comment" title="Delete" @click="remove" />
        </template>
      </div>
      <template v-if="editing">
        <markdown-editor v-model="draft" :project="project" @submit="save" />
        <div class="gl-mt-2 gl-flex gl-gap-2">
          <gl-button variant="confirm" size="small" :loading="busy" :disabled="!draft.trim()" @click="save">Save comment</gl-button>
          <gl-button size="small" @click="editing = false">Cancel</gl-button>
        </div>
      </template>
      <markdown-view v-else :text="note.body" :project-path="project.path_with_namespace" />
      <p v-if="error" class="gl-mt-2 gl-text-danger">{{ error }}</p>
    </div>
  </div>
</template>

<script>
import { GlButton, GlIcon } from '@gitlab/ui';
import { api } from '../api';
import { confirmAction } from '../confirm';
import { session } from '../session';
import MarkdownEditor from './MarkdownEditor.vue';
import MarkdownView from './MarkdownView.vue';
import TimeAgo from './TimeAgo.vue';
import UserLink from './UserLink.vue';

// A comment; with `apiBase` (…/notes) its author can edit or delete it. Emits "changed".
export default {
  name: 'NoteItem',
  components: { GlButton, GlIcon, MarkdownEditor, MarkdownView, TimeAgo, UserLink },
  props: {
    note: { type: Object, required: true },
    project: { type: Object, required: true },
    apiBase: { type: String, default: null },
  },
  data: () => ({ editing: false, draft: '', busy: false, error: '' }),
  computed: {
    mine() {
      return Boolean(session.user && this.note.author && session.user.id === this.note.author.id);
    },
  },
  methods: {
    startEdit() {
      this.draft = this.note.body;
      this.editing = true;
    },
    async save() {
      this.busy = true;
      this.error = '';
      try {
        await api.put(`${this.apiBase}/${this.note.id}`, { body: this.draft });
        this.editing = false;
        this.$emit('changed');
      } catch (e) {
        this.error = e.message;
      } finally {
        this.busy = false;
      }
    },
    async remove() {
      if (!(await confirmAction({ title: 'Delete comment', body: 'Are you sure you want to delete this comment?', ok: 'Delete comment' }))) return;
      try {
        await api.del(`${this.apiBase}/${this.note.id}`);
        this.$emit('changed');
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
