<template>
  <div v-if="note.system" :id="`note_${note.id}`" class="gl-py-2 gl-pl-3 gl-text-sm gl-text-subtle" :class="{ 'note-target': targeted }">
    <div class="gl-flex gl-items-baseline gl-gap-2">
      <gl-icon name="information-o" :size="14" class="gl-shrink-0" />
      <span>
        <user-link v-if="note.author" :user="note.author" :size="16" />
        <!-- shortcut: one POST /markdown per system note, render from the API's body_html once notes carry it. -->
        <markdown-view class="md-inline" :text="note.body" :project-path="project.path_with_namespace" /> ·
        <router-link :to="{ hash: `#note_${note.id}` }" class="gl-text-subtle"><time-ago :date="note.created_at" /></router-link>
        <template v-if="describesChange">
          ·
          <gl-button variant="link" class="!gl-text-sm" @click="toggleDiff">
            {{ diff === null ? 'Compare with previous version' : 'Hide changes' }}
          </gl-button>
        </template>
      </span>
    </div>
    <diff-file v-if="diff" class="gl-mb-0 gl-mt-2" :file="diff" :project="project" />
    <p v-if="error" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ error }}</p>
  </div>
  <div v-else :id="`note_${note.id}`" class="gl-flex gl-gap-3 gl-py-3" :class="{ 'note-target': targeted }">
    <user-link :user="note.author" :show-name="false" :size="32" class="gl-shrink-0 gl-self-start" />
    <div class="gl-min-w-0 gl-grow">
      <div class="gl-mb-2 gl-flex gl-flex-wrap gl-items-center gl-gap-2">
        <router-link v-if="note.author" :to="`/${note.author.username}`" class="gl-font-bold gl-text-default">
          {{ note.author.name }}
        </router-link>
        <status-emoji v-if="note.author" :user="note.author" show-busy />
        <span v-if="note.author" class="gl-text-subtle">@{{ note.author.username }}</span>
        <span class="gl-text-subtle">· <router-link :to="{ hash: `#note_${note.id}` }" class="gl-text-subtle"><time-ago :date="note.created_at" /></router-link></span>
        <span v-if="note.updated_at && note.updated_at !== note.created_at" class="gl-text-sm gl-text-subtle">(edited)</span>
        <div class="gl-grow"></div>
        <span v-if="apiBase && !editing" class="gl-flex gl-shrink-0">
          <gl-button v-if="canEdit" icon="pencil" size="small" category="tertiary" aria-label="Edit comment" title="Edit" @click="startEdit" />
          <gl-button v-if="mine || canDelete" icon="remove" size="small" category="tertiary" aria-label="Delete comment" title="Delete" @click="remove" />
        </span>
      </div>
      <template v-if="editing">
        <markdown-editor v-model="draft" :project="project" @submit="save" />
        <div class="gl-mt-2 gl-flex gl-gap-2">
          <gl-button variant="confirm" size="small" :loading="busy" :disabled="!draft.trim()" @click="save">Save comment</gl-button>
          <gl-button size="small" @click="editing = false">Cancel</gl-button>
        </div>
      </template>
      <div v-else-if="parts">
        <template v-for="(part, i) in parts">
          <markdown-view v-if="part.text !== undefined" :key="i" :text="part.text" :project-path="project.path_with_namespace" />
          <suggestion-item v-else-if="note.suggestions[part.suggestion]" :key="i" :suggestion="note.suggestions[part.suggestion]" :path="note.position ? note.position.new_path : ''" :project="project" />
        </template>
      </div>
      <markdown-view v-else :text="note.body" :project-path="project.path_with_namespace" :tasks="Boolean(issuable && apiBase && mine)" @toggle-task="toggleTask" />
      <awards-bar
        v-if="issuable && apiBase && !editing && (awards.length || issuable.canAward)"
        class="gl-mt-2"
        :awards="awards"
        :path="`${apiBase}/${note.id}/award_emoji`"
        :can-award="issuable.canAward"
        @change="$set(issuable.reactions.notes, note.id, $event)"
      />
      <p v-if="error" class="gl-mt-2 gl-text-danger">{{ error }}</p>
    </div>
  </div>
</template>

<script>
import { GlButton, GlIcon } from '@gitlab/ui';
import { api } from '../api';
import { confirmAction } from '../confirm';
import { splitSuggestions } from '../review';
import { session } from '../session';
import { accessLevel, ACCESS } from '../utils';
import AwardsBar from './AwardsBar.vue';
import DiffFile from './DiffFile.vue';
import MarkdownEditor from './MarkdownEditor.vue';
import MarkdownView from './MarkdownView.vue';
import StatusEmoji from './StatusEmoji.vue';
import SuggestionItem from './SuggestionItem.vue';
import TimeAgo from './TimeAgo.vue';
import UserLink from './UserLink.vue';

// A comment; with `apiBase` (…/notes) its author can edit it, and the author or a Maintainer can delete it.
// Emits "changed". Inside an issue or MR page (`issuable` provided) it also shows reactions, clickable
// tasks for its author and, on "changed the description", the description diff.
export default {
  name: 'NoteItem',
  components: { AwardsBar, DiffFile, GlButton, GlIcon, MarkdownEditor, MarkdownView, StatusEmoji, SuggestionItem, TimeAgo, UserLink },
  inject: { issuable: { default: null } },
  props: {
    note: { type: Object, required: true },
    project: { type: Object, required: true },
    apiBase: { type: String, default: null },
  },
  data: () => ({ editing: false, draft: '', busy: false, error: '', diff: null }),
  computed: {
    mine() {
      return Boolean(session.user && this.note.author && session.user.id === this.note.author.id);
    },
    // Not on a locked discussion, unless the user may still comment there.
    canEdit() {
      return this.mine && (!this.issuable || this.issuable.canAward);
    },
    canDelete() {
      return accessLevel(this.project) >= ACCESS.MAINTAINER;
    },
    targeted() {
      return this.$route.hash === `#note_${this.note.id}`;
    },
    awards() {
      return this.issuable.reactions.notes[this.note.id] || [];
    },
    // Comments with suggestions render their text around the suggestion diffs (no clickable tasks).
    parts() {
      return this.note.suggestions && this.note.suggestions.length ? splitSuggestions(this.note.body) : null;
    },
    describesChange() {
      return Boolean(this.issuable && /^changed the description/.test(this.note.body));
    },
  },
  methods: {
    startEdit() {
      this.draft = this.note.body;
      this.editing = true;
    },
    async save() {
      if (this.busy || !this.draft.trim()) return;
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
    async toggleTask({ index, checked, box }) {
      this.error = '';
      try {
        await api.post(this.issuable.tasksUrl, { index, checked, note_id: this.note.id });
        this.$emit('changed');
      } catch (e) {
        box.checked = !checked;
        this.error = e.message;
      }
    },
    // The version saved by this system note: its text before the change and the diff to the next one.
    async toggleDiff() {
      if (this.diff) {
        this.diff = null;
        return;
      }
      this.error = '';
      try {
        const v = (await api.get(this.issuable.versionsUrl)).find((x) => x.note_id === this.note.id);
        if (!v) throw new Error('This version is no longer available.');
        this.diff = Object.freeze({ old_path: 'Description', new_path: 'Description', diff: v.diff });
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
