<template>
  <div v-if="discussion.individual_note && first.system" class="gl-border-l-2 gl-border-l-solid gl-border-default gl-ml-4">
    <note-item :note="first" :project="project" />
  </div>
  <div v-else class="gl-mb-4 gl-rounded-base gl-border-1 gl-border-solid gl-border-default">
    <div
      v-if="position && showPosition"
      class="gl-flex gl-flex-wrap gl-items-center gl-gap-2 gl-border-b-1 gl-border-b-solid gl-border-default gl-bg-subtle gl-px-4 gl-py-2 gl-text-sm"
    >
      <gl-icon name="doc-code" :size="14" />
      <span>Commented on <code>{{ position.new_path || position.old_path }}</code> line {{ position.new_line || position.old_line }}</span>
      <gl-badge v-if="outdated" variant="warning">Outdated</gl-badge>
      <router-link v-else-if="diffsUrl" :to="diffsUrl" class="gl-text-sm">View in changes</router-link>
    </div>
    <div class="gl-px-4">
      <note-item
        v-for="note in discussion.notes"
        :key="note.id"
        :note="note"
        :project="project"
        :api-base="notesApi"
        class="gl-border-b-1 gl-border-b-solid gl-border-default last:gl-border-b-0"
        @changed="$emit('changed')"
      />
      <draft-note v-for="d in drafts" :key="d.id" :draft="d" :project="project" :mr-api="mrApi" class="gl-mt-3" @changed="$emit('drafts-changed')" />
    </div>
    <div
      v-if="discussion.resolvable || canReply"
      class="gl-flex gl-flex-wrap gl-items-start gl-gap-3 gl-border-t-1 gl-border-t-solid gl-border-default gl-bg-subtle gl-px-4 gl-py-3"
    >
      <div v-if="canReply" class="gl-min-w-0 gl-grow">
        <template v-if="replying">
          <markdown-editor ref="editor" v-model="reply" :project="project" :rows="3" label="Reply" placeholder="Reply…" @submit="send(reviewing)" />
          <div class="gl-mt-2 gl-flex gl-flex-wrap gl-gap-2">
            <template v-if="addDraft">
              <gl-button variant="confirm" size="small" :loading="busy" :disabled="!reply.trim()" @click="send(true)">
                {{ reviewing ? 'Add to review' : 'Start a review' }}
              </gl-button>
              <gl-button size="small" :loading="busy" :disabled="!reply.trim()" @click="send(false)">Reply now</gl-button>
            </template>
            <gl-button v-else variant="confirm" size="small" :loading="busy" :disabled="!reply.trim()" @click="send(false)">Reply</gl-button>
            <gl-button size="small" @click="replying = false">Cancel</gl-button>
          </div>
        </template>
        <gl-form-input v-else placeholder="Reply…" @focus="openReply" />
      </div>
      <gl-button v-if="discussion.resolvable && canResolve" :loading="resolving" @click="toggleResolved">
        {{ discussion.resolved ? 'Unresolve thread' : 'Resolve thread' }}
      </gl-button>
      <gl-badge v-else-if="discussion.resolvable && discussion.resolved" variant="success" icon="check-circle">Resolved</gl-badge>
      <p v-if="error" class="gl-m-0 gl-w-full gl-text-danger">{{ error }}</p>
    </div>
  </div>
</template>

<script>
import { GlBadge, GlButton, GlFormInput, GlIcon } from '@gitlab/ui';
import { api } from '../api';
import MarkdownEditor from './MarkdownEditor.vue';
import DraftNote from './DraftNote.vue';
import NoteItem from './NoteItem.vue';

// An issue or merge request discussion: notes, reply box and resolve toggle. Emits "changed" (with the
// reply response and body after a reply). With `addDraft(discussionId, body)` replies can go to the
// user's review; their pending `drafts` show at the end (emits "drafts-changed" after edits).
export default {
  name: 'DiscussionThread',
  components: { DraftNote, GlBadge, GlButton, GlFormInput, GlIcon, MarkdownEditor, NoteItem },
  props: {
    discussion: { type: Object, required: true },
    project: { type: Object, required: true },
    mrApi: { type: String, required: true }, // /projects/:id/merge_requests/:iid or /projects/:id/issues/:iid
    canReply: { type: Boolean, default: false },
    canResolve: { type: Boolean, default: false },
    diffRefs: { type: Object, default: null },
    showPosition: { type: Boolean, default: false },
    diffsUrl: { type: String, default: null },
    addDraft: { type: Function, default: null },
    reviewing: { type: Boolean, default: false },
    drafts: { type: Array, default: () => [] },
  },
  data: () => ({ replying: false, reply: '', busy: false, resolving: false, error: '' }),
  computed: {
    first() {
      return this.discussion.notes[0];
    },
    position() {
      return this.first.position || null;
    },
    outdated() {
      return Boolean(this.position && this.diffRefs && this.position.head_sha !== this.diffRefs.head_sha);
    },
    notesApi() {
      return `${this.mrApi}/notes`;
    },
  },
  methods: {
    openReply() {
      this.replying = true;
      this.$nextTick(() => this.$refs.editor?.focus());
    },
    async send(asDraft) {
      if (this.busy || !this.reply.trim()) return;
      this.busy = true;
      this.error = '';
      try {
        const body = this.reply;
        if (asDraft && this.addDraft) {
          await this.addDraft(this.discussion.id, body);
          this.reply = '';
          this.replying = false;
          return;
        }
        const res = await api.post(`${this.mrApi}/discussions/${this.discussion.id}/notes`, { body });
        this.reply = '';
        this.replying = false;
        this.$emit('changed', res, body); // the page reloads more when the reply held quick actions
      } catch (e) {
        this.error = e.message;
      } finally {
        this.busy = false;
      }
    },
    async toggleResolved() {
      this.resolving = true;
      this.error = '';
      try {
        await api.put(`${this.mrApi}/discussions/${this.discussion.id}`, null, { resolved: !this.discussion.resolved });
        this.$emit('changed');
      } catch (e) {
        this.error = e.message;
      } finally {
        this.resolving = false;
      }
    },
  },
};
</script>
