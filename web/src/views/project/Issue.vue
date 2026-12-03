<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="!issue && !error" size="md" class="gl-my-5" />
    <template v-if="issue">
      <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-pb-3">
        <gl-badge :variant="issue.state === 'opened' ? 'success' : 'info'" :icon="issue.state === 'opened' ? 'issues' : 'issue-closed'">
          {{ issue.state === 'opened' ? 'Open' : 'Closed' }}
        </gl-badge>
        <span class="gl-text-subtle">
          Issue #{{ issue.iid }} created <time-ago :date="issue.created_at" /> by
          <user-link :user="issue.author" :size="16" />
        </span>
        <div class="gl-grow"></div>
        <gl-button v-if="canEdit && !editing" @click="startEdit">Edit</gl-button>
        <gl-button v-if="canEdit" :loading="toggling" @click="toggleState">{{ issue.state === 'opened' ? 'Close issue' : 'Reopen issue' }}</gl-button>
        <gl-button v-if="level >= 50" variant="danger" category="secondary" @click="remove">Delete</gl-button>
      </div>

      <div class="gl-flex gl-flex-wrap gl-gap-6">
        <div class="gl-min-w-0 gl-flex-1">
          <template v-if="editing">
            <gl-form-group label="Title" label-for="issue-title">
              <gl-form-input id="issue-title" v-model="draft.title" />
            </gl-form-group>
            <gl-form-group label="Description">
              <markdown-editor v-model="draft.description" :project="project" :rows="10" @submit="saveEdit" />
            </gl-form-group>
            <div class="gl-flex gl-gap-2">
              <gl-button variant="confirm" :loading="saving" :disabled="!draft.title.trim()" @click="saveEdit">Save changes</gl-button>
              <gl-button @click="editing = false">Cancel</gl-button>
            </div>
          </template>
          <template v-else>
            <h1 class="gl-mt-0 gl-text-size-h1">{{ issue.title }}</h1>
            <markdown-view v-if="issue.description" :text="issue.description" :project-path="project.path_with_namespace" />
            <p v-else class="gl-text-subtle">No description.</p>
          </template>

          <h2 class="gl-mt-6 gl-heading-3">Activity</h2>
          <div class="gl-border-t-1 gl-border-t-solid gl-border-default">
            <note-item
              v-for="note in notes"
              :key="note.id"
              :note="note"
              :project="project"
              :api-base="notesApi"
              class="gl-border-b-1 gl-border-b-solid gl-border-default"
              @changed="loadNotes"
            />
          </div>
          <div v-if="canComment" class="gl-mt-4">
            <markdown-editor v-model="comment" :project="project" @submit="addNote" />
            <div class="gl-mt-2 gl-flex gl-gap-2">
              <gl-button variant="confirm" :loading="posting" :disabled="!comment.trim()" @click="addNote">Comment</gl-button>
              <gl-button v-if="canEdit" :loading="toggling" :disabled="posting" @click="commentAndToggle">
                {{ issue.state === 'opened' ? (comment.trim() ? 'Comment & close issue' : 'Close issue') : (comment.trim() ? 'Comment & reopen issue' : 'Reopen issue') }}
              </gl-button>
            </div>
          </div>
          <p v-else-if="!session.user" class="gl-mt-4 gl-text-subtle">
            <router-link :to="{ path: '/users/sign_in', query: { redirect: $route.fullPath } }">Sign in</router-link> to comment.
          </p>
        </div>
        <issuable-sidebar class="gl-w-full md:gl-w-28" :project="project" :item="issue" kind="issues" :can-edit="canManage" :labels="labels" @updated="issue = $event" />
      </div>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import IssuableSidebar from '../../components/IssuableSidebar.vue';
import MarkdownEditor from '../../components/MarkdownEditor.vue';
import MarkdownView from '../../components/MarkdownView.vue';
import NoteItem from '../../components/NoteItem.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { session } from '../../session';
import { accessLevel, ACCESS, canParticipate, projectApi, projectUrl } from '../../utils';

export default {
  name: 'ProjectIssue',
  components: { GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlLoadingIcon, IssuableSidebar, MarkdownEditor, MarkdownView, NoteItem, TimeAgo, UserLink },
  props: { project: { type: Object, required: true } },
  data: () => ({
    session, issue: null, notes: [], labels: [], comment: '', posting: false, toggling: false,
    editing: false, draft: { title: '', description: '' }, saving: false, error: '',
  }),
  computed: {
    apiBase() {
      return projectApi(this.project, `/issues/${this.$route.params.iid}`);
    },
    notesApi() {
      return `${this.apiBase}/notes`;
    },
    level() {
      return accessLevel(this.project);
    },
    canManage() {
      return this.level >= ACCESS.REPORTER;
    },
    canEdit() {
      return this.canManage || Boolean(session.user && this.issue.author && this.issue.author.id === session.user.id);
    },
    canComment() {
      return canParticipate(this.project) && !this.issue.discussion_locked;
    },
  },
  watch: {
    '$route.params.iid': { handler: 'load', immediate: true },
  },
  methods: {
    async load() {
      this.issue = null;
      this.error = '';
      try {
        this.issue = await api.get(this.apiBase);
        document.title = `${this.issue.title} (#${this.issue.iid}) · ${this.project.name}`;
        await this.loadNotes();
        this.labels = await api.all(projectApi(this.project, '/labels'));
      } catch (e) {
        this.error = e.status === 404 ? 'Issue not found.' : e.message;
      }
    },
    async loadNotes() {
      this.notes = await api.all(this.notesApi, { sort: 'asc', order_by: 'created_at' });
    },
    async addNote() {
      if (!this.comment.trim()) return;
      this.posting = true;
      try {
        await api.post(this.notesApi, { body: this.comment });
        this.comment = '';
        await this.loadNotes();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.posting = false;
      }
    },
    async toggleState() {
      this.toggling = true;
      try {
        this.issue = await api.put(this.apiBase, { state_event: this.issue.state === 'opened' ? 'close' : 'reopen' });
        await this.loadNotes();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.toggling = false;
      }
    },
    async commentAndToggle() {
      if (this.comment.trim()) await this.addNote();
      await this.toggleState();
    },
    startEdit() {
      this.draft = { title: this.issue.title, description: this.issue.description || '' };
      this.editing = true;
    },
    async saveEdit() {
      this.saving = true;
      try {
        this.issue = await api.put(this.apiBase, { title: this.draft.title, description: this.draft.description });
        this.editing = false;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
    async remove() {
      if (!(await confirmAction({ title: 'Delete issue', body: 'This issue will be permanently deleted. This cannot be undone.', ok: 'Delete issue' }))) return;
      try {
        await api.del(this.apiBase);
        this.$router.push(projectUrl(this.project, '/-/issues')).catch(() => {});
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
