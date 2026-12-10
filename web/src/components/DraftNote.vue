<template>
  <div class="gl-mb-2 gl-flex gl-gap-3 gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-bg-default gl-p-3">
    <user-link :user="me" :show-name="false" :size="32" class="gl-shrink-0 gl-self-start" />
    <div class="gl-min-w-0 gl-grow">
      <div class="gl-mb-2 gl-flex gl-flex-wrap gl-items-center gl-gap-2">
        <span class="gl-font-bold">{{ me.name }}</span>
        <gl-badge variant="warning">Pending</gl-badge>
        <div class="gl-grow"></div>
        <span v-if="!editing" class="gl-flex gl-shrink-0">
          <gl-button icon="pencil" size="small" category="tertiary" aria-label="Edit pending comment" title="Edit" @click="startEdit" />
          <gl-button icon="remove" size="small" category="tertiary" aria-label="Delete pending comment" title="Delete" @click="remove" />
        </span>
      </div>
      <template v-if="editing">
        <markdown-editor v-model="text" :project="project" :rows="4" label="Pending comment" @submit="save" />
        <div class="gl-mt-2 gl-flex gl-gap-2">
          <gl-button variant="confirm" size="small" :loading="busy" :disabled="!text.trim()" @click="save">Save comment</gl-button>
          <gl-button size="small" @click="editing = false">Cancel</gl-button>
        </div>
      </template>
      <markdown-view v-else :text="draft.note" :project-path="project.path_with_namespace" />
      <p v-if="error" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ error }}</p>
    </div>
  </div>
</template>

<script>
import { GlBadge, GlButton } from '@gitlab/ui';
import { api } from '../api';
import { confirmAction } from '../confirm';
import { session } from '../session';
import MarkdownEditor from './MarkdownEditor.vue';
import MarkdownView from './MarkdownView.vue';
import UserLink from './UserLink.vue';

// A pending review comment of the current user (E3.2), editable and deletable until the review is
// submitted. Emits "changed".
export default {
  name: 'DraftNote',
  components: { GlBadge, GlButton, MarkdownEditor, MarkdownView, UserLink },
  props: {
    draft: { type: Object, required: true },
    project: { type: Object, required: true },
    mrApi: { type: String, required: true },
  },
  data: () => ({ editing: false, text: '', busy: false, error: '' }),
  computed: {
    me() {
      return session.user;
    },
    url() {
      return `${this.mrApi}/draft_notes/${this.draft.id}`;
    },
  },
  methods: {
    startEdit() {
      this.text = this.draft.note;
      this.editing = true;
    },
    async save() {
      if (this.busy || !this.text.trim()) return;
      this.busy = true;
      this.error = '';
      try {
        await api.put(this.url, { note: this.text });
        this.editing = false;
        this.$emit('changed');
      } catch (e) {
        this.error = e.message;
      } finally {
        this.busy = false;
      }
    },
    async remove() {
      if (!(await confirmAction({ title: 'Delete pending comment', body: 'Delete this pending comment? It was not published yet.', ok: 'Delete comment' }))) return;
      try {
        await api.del(this.url);
        this.$emit('changed');
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
