<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="info" variant="info" class="app-toast" @dismiss="info = ''">{{ info }}</gl-alert>
    <gl-loading-icon v-if="!issue && !error" size="md" class="gl-my-5" />
    <template v-if="issue">
      <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-pb-3">
        <gl-badge :variant="issue.state === 'opened' ? 'success' : 'info'" :icon="issue.state === 'opened' ? 'issues' : 'issue-closed'">
          {{ issue.state === 'opened' ? 'Open' : 'Closed' }}
        </gl-badge>
        <gl-badge v-if="issue.state === 'opened' && blockedBy.length" variant="danger" icon="entity-blocked">Blocked</gl-badge>
        <span class="gl-text-subtle">
          Issue #{{ issue.iid }} created <time-ago :date="issue.created_at" /> by
          <user-link :user="issue.author" :size="16" />
          <template v-if="issue.state === 'closed' && issue.closed_at">
            · Closed <template v-if="issue.closed_by">by <user-link :user="issue.closed_by" :size="16" /></template> <time-ago :date="issue.closed_at" />
          </template>
        </span>
        <span v-if="tasks.count" class="gl-flex gl-items-center gl-gap-1 gl-text-subtle">
          <gl-icon name="list-task" />{{ tasks.completed_count }} of {{ tasks.count }} checklist items completed
        </span>
        <div class="gl-grow"></div>
        <gl-button v-if="canEdit && !editing" @click="startEdit">Edit</gl-button>
        <gl-button v-if="canEdit" :loading="toggling" @click="toggleState()">{{ issue.state === 'opened' ? 'Close issue' : 'Reopen issue' }}</gl-button>
        <gl-button v-if="level >= 50" variant="danger" category="secondary" @click="remove">Delete</gl-button>
        <p v-if="actionError" class="gl-m-0 gl-w-full gl-text-danger">{{ actionError }}</p>
      </div>

      <div class="gl-flex gl-flex-wrap gl-gap-6">
        <div class="gl-min-w-0 gl-flex-1">
          <template v-if="editing">
            <gl-form-group label="Title" label-for="issue-title">
              <gl-form-input id="issue-title" v-model="draft.title" />
            </gl-form-group>
            <gl-form-group label="Description">
              <markdown-editor
                ref="descEditor"
                v-model="draft.description"
                :project="project"
                :rows="10"
                label="Description"
                :draft-key="draftKey('description')"
                kind="issues"
                @submit="saveEdit"
              />
            </gl-form-group>
            <div class="gl-flex gl-gap-2">
              <gl-button variant="confirm" :loading="saving" :disabled="!draft.title.trim()" @click="saveEdit">Save changes</gl-button>
              <gl-button @click="cancelEdit">Cancel</gl-button>
            </div>
            <p v-if="editError" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ editError }}</p>
          </template>
          <template v-else>
            <h1 class="gl-mt-0 gl-text-size-h1 gl-wrap-anywhere">{{ issue.title }}</h1>
            <markdown-view
              v-if="issue.description"
              :text="issue.description"
              :project-path="project.path_with_namespace"
              :tasks="canEdit"
              @toggle-task="toggleTask"
            />
            <p v-else class="gl-text-subtle">No description.</p>
          </template>
          <awards-bar
            v-if="reactions.awards.length || canComment"
            class="gl-mt-4"
            :awards="reactions.awards"
            :path="`${apiBase}/award_emoji`"
            :can-award="canComment"
            @change="reactions.awards = $event; recheckTodos()"
          />
          <create-merge-request v-if="canCreateMr" :key="issue.iid" class="gl-mt-4" :project="project" :issue="issue" />

          <issue-links :project="project" :issue="issue" :links="links" :can-edit="canManage" @changed="refreshIssue" />

          <section v-if="mergeRequests.length" class="gl-mt-5 gl-rounded-base gl-border-1 gl-border-solid gl-border-default">
            <div class="gl-flex gl-items-center gl-gap-2 gl-border-b-1 gl-border-b-solid gl-border-default gl-bg-subtle gl-px-4 gl-py-2">
              <h2 class="gl-m-0 gl-text-base gl-font-bold">Related merge requests</h2>
              <gl-badge>{{ issue.merge_requests_count || mergeRequests.length }}</gl-badge>
            </div>
            <ul class="gl-m-0 gl-list-none gl-px-4 gl-py-2">
              <li v-for="m in mergeRequests" :key="m.id" class="gl-flex gl-flex-wrap gl-items-center gl-gap-2 gl-py-1">
                <gl-badge :variant="mrState(m).variant" :icon="mrState(m).icon">{{ mrState(m).text }}</gl-badge>
                <router-link :to="url(`/-/merge_requests/${m.iid}`)" class="gl-min-w-0 gl-truncate">{{ m.title }}</router-link>
                <span class="gl-text-subtle">!{{ m.iid }}</span>
                <span v-if="m.closes" class="gl-text-sm gl-text-subtle">· closes this issue</span>
                <status-badge v-if="m.head_pipeline || m.pipeline" :status="(m.head_pipeline || m.pipeline).status" />
              </li>
            </ul>
          </section>

          <div class="gl-mt-6 gl-flex gl-flex-wrap gl-items-center gl-gap-2">
            <h2 class="gl-m-0 gl-grow gl-heading-3">Activity</h2>
            <gl-collapsible-listbox v-model="activitySort" :items="$options.SORTS" size="small" header-text="Sort" />
            <gl-collapsible-listbox v-model="activityFilter" :items="$options.FILTERS" size="small" header-text="Show" />
          </div>
          <div class="gl-mt-3">
            <discussion-thread
              v-for="d in shownDiscussions"
              :key="d.id"
              :discussion="d"
              :project="project"
              :mr-api="apiBase"
              :can-reply="canComment"
              @changed="refreshActivity"
            />
            <p v-if="!shownDiscussions.length" class="gl-text-subtle">No activity to show.</p>
          </div>
          <p v-if="issue.discussion_locked" class="gl-mb-0 gl-mt-4 gl-flex gl-items-center gl-gap-2 gl-text-subtle">
            <gl-icon name="lock" />This issue is locked. Only project members with at least the Reporter role can comment.
          </p>
          <div v-if="canComment" class="gl-mt-4">
            <markdown-editor ref="commentEditor" v-model="comment" :project="project" :draft-key="draftKey('comment')" kind="issues" @submit="addNote()" />
            <div class="gl-mt-2 gl-flex gl-flex-wrap gl-gap-2">
              <gl-button variant="confirm" :loading="posting" :disabled="!comment.trim()" @click="addNote()">Comment</gl-button>
              <gl-button :disabled="posting || !comment.trim()" @click="addNote(true)">Start thread</gl-button>
              <gl-button v-if="canEdit" :loading="toggling" :disabled="posting" @click="commentAndToggle">
                {{ issue.state === 'opened' ? (comment.trim() ? 'Comment & close issue' : 'Close issue') : (comment.trim() ? 'Comment & reopen issue' : 'Reopen issue') }}
              </gl-button>
            </div>
            <p v-if="commentError" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ commentError }}</p>
          </div>
          <p v-else-if="!session.user && !issue.discussion_locked" class="gl-mt-4 gl-text-subtle">
            <router-link :to="{ path: '/users/sign_in', query: { redirect: $route.fullPath } }">Sign in</router-link> to comment.
          </p>
        </div>
        <issuable-sidebar ref="sidebar" class="gl-w-full md:gl-w-28" :project="project" :item="issue" kind="issues" :can-edit="canManage" :labels="labels" @updated="onUpdated" />
      </div>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlCollapsibleListbox, GlFormGroup, GlFormInput, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import AwardsBar from '../../components/AwardsBar.vue';
import CreateMergeRequest from '../../components/CreateMergeRequest.vue';
import DiscussionThread from '../../components/DiscussionThread.vue';
import IssuableSidebar from '../../components/IssuableSidebar.vue';
import IssueLinks from '../../components/IssueLinks.vue';
import MarkdownEditor from '../../components/MarkdownEditor.vue';
import MarkdownView from '../../components/MarkdownView.vue';
import StatusBadge from '../../components/StatusBadge.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { activityView } from '../../issuable';
import { session } from '../../session';
import { accessLevel, ACCESS, canParticipate, projectApi, projectUrl } from '../../utils';

const SORT_KEY = 'gitrs-activity-sort';
const FILTER_KEY = 'gitrs-activity-filter';
const stored = (key, fallback) => {
  try {
    return localStorage.getItem(key) || fallback;
  } catch {
    return fallback;
  }
};
// A notes/discussions POST whose body held only quick actions: 202 with their summary, no note.
const isCommands = (res) => Boolean(res && Array.isArray(res.summary) && !res.id);
// Comments mixing text and quick actions get a normal 201: reload the issue when a line looks like one.
const hasCommandLine = (body) => /^\/\w/m.test(body || '');

export default {
  name: 'ProjectIssue',
  components: {
    AwardsBar, CreateMergeRequest, DiscussionThread, GlAlert, GlBadge, GlButton, GlCollapsibleListbox, GlFormGroup, GlFormInput, GlIcon,
    GlLoadingIcon, IssuableSidebar, IssueLinks, MarkdownEditor, MarkdownView, StatusBadge, TimeAgo, UserLink,
  },
  SORTS: [
    { value: 'asc', text: 'Oldest first' },
    { value: 'desc', text: 'Newest first' },
  ],
  FILTERS: [
    { value: 'all', text: 'All activity' },
    { value: 'comments', text: 'Comments only' },
    { value: 'history', text: 'History only' },
  ],
  // Reactions, task toggles and description versions for the NoteItems of this page.
  provide() {
    const vm = this;
    return {
      issuable: {
        reactions: this.reactions,
        get canAward() {
          return vm.canComment;
        },
        get tasksUrl() {
          return vm.internalApi('/toggle_task');
        },
        get versionsUrl() {
          return vm.internalApi('/description_versions');
        },
      },
    };
  },
  props: { project: { type: Object, required: true } },
  data: () => ({
    session, issue: null, discussions: [], labels: [], links: [], mergeRequests: [], reactions: { awards: [], notes: {} },
    comment: '', posting: false, toggling: false, editing: false, draft: { title: '', description: '' }, saving: false,
    error: '', info: '', infoTimer: null, actionError: '', editError: '', commentError: '', activitySeq: 0,
    activitySort: stored(SORT_KEY, 'asc'), activityFilter: stored(FILTER_KEY, 'all'),
  }),
  computed: {
    iid() {
      return this.$route.params.iid;
    },
    apiBase() {
      return projectApi(this.project, `/issues/${this.iid}`);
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
      // Locked discussions stay open to Reporter+, as the API allows.
      return canParticipate(this.project) && (!this.issue.discussion_locked || this.canManage);
    },
    canCreateMr() {
      return this.level >= ACCESS.DEVELOPER && this.issue.state === 'opened' && Boolean(this.project.default_branch);
    },
    tasks() {
      return this.issue.task_completion_status || { count: 0, completed_count: 0 };
    },
    blockedBy() {
      return this.links.filter((l) => l.link_type === 'is_blocked_by' && l.state === 'opened');
    },
    shownDiscussions() {
      return activityView(this.discussions, { sort: this.activitySort, filter: this.activityFilter });
    },
  },
  watch: {
    activitySort(v) {
      this.persist(SORT_KEY, v);
    },
    activityFilter(v) {
      this.persist(FILTER_KEY, v);
    },
  },
  created() {
    this.load();
  },
  beforeDestroy() {
    clearTimeout(this.infoTimer);
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    internalApi(s) {
      return `/-/projects/${this.project.id}/issues/${this.iid}${s}`;
    },
    draftKey(field) {
      return `${this.project.id}:issues:${this.iid}:${field}`;
    },
    persist(key, v) {
      try {
        localStorage.setItem(key, v);
      } catch {
        // storage disabled: the choice lasts for this page only
      }
    },
    mrState(m) {
      return {
        opened: { variant: 'success', icon: 'merge-request-open', text: 'Open' },
        merged: { variant: 'info', icon: 'merge', text: 'Merged' },
        closed: { variant: 'danger', icon: 'merge-request-close', text: 'Closed' },
      }[m.state] || { variant: 'neutral', icon: 'merge-request', text: m.state };
    },
    showInfo(summary) {
      this.info = summary.length ? summary.join(' ') : 'Commands applied.';
      clearTimeout(this.infoTimer);
      this.infoTimer = setTimeout(() => {
        this.info = '';
      }, 8000);
    },
    async load() {
      const iid = this.iid;
      try {
        const issue = await api.get(this.apiBase);
        if (iid !== this.iid) return; // a newer navigation won
        this.issue = issue;
        document.title = `${this.issue.title} (#${this.issue.iid}) · ${this.project.name}`;
        this.loadLinks();
        this.loadMergeRequests();
        await this.loadActivity();
        // The notes render after the router tried to scroll to #note_<id>.
        if (/^#note_\d+$/.test(this.$route.hash)) this.$nextTick(() => document.getElementById(this.$route.hash.slice(1))?.scrollIntoView({ block: 'center' }));
        this.labels = await api.all(projectApi(this.project, '/labels'));
      } catch (e) {
        this.error = e.status === 404 ? 'Issue not found.' : e.message;
      }
    },
    // Discussions (comments, threads, system notes) and every reaction of the page.
    async loadActivity() {
      const seq = ++this.activitySeq;
      const [discussions, reactions] = await Promise.all([
        api.all(`${this.apiBase}/discussions`),
        api.get(this.internalApi('/reactions')).catch(() => null),
      ]);
      if (seq !== this.activitySeq) return; // a slower, older request must not overwrite a newer one
      this.discussions = discussions;
      if (reactions) {
        this.reactions.awards = reactions.awards;
        this.reactions.notes = reactions.notes;
      }
    },
    async loadLinks() {
      try {
        this.links = await api.get(`${this.apiBase}/links`);
      } catch {
        this.links = [];
      }
    },
    async loadMergeRequests() {
      try {
        const [related, closing] = await Promise.all([
          api.get(`${this.apiBase}/related_merge_requests`),
          api.get(`${this.apiBase}/closed_by`),
        ]);
        const closes = new Set(closing.map((m) => m.id));
        const seen = new Set();
        this.mergeRequests = [...closing, ...related]
          .filter((m) => !seen.has(m.id) && seen.add(m.id))
          .map((m) => ({ ...m, closes: closes.has(m.id) }));
      } catch {
        this.mergeRequests = []; // merge requests disabled or not readable
      }
    },
    // After links or quick actions changed the issue elsewhere.
    async refreshIssue() {
      try {
        this.issue = await api.get(this.apiBase);
      } catch (e) {
        this.actionError = e.message;
      }
      this.loadLinks();
      this.loadActivity();
    },
    // Commenting, reacting and closing mark the user's todos on the issue as done on the server.
    recheckTodos() {
      this.$refs.sidebar?.loadTodos();
    },
    refreshActivity(res, body) {
      this.recheckTodos();
      if (isCommands(res)) this.showInfo(res.summary);
      if (isCommands(res) || hasCommandLine(body)) this.refreshIssue();
      else this.loadActivity();
    },
    // Resolves to true once the comment is saved (or its quick actions ran).
    async addNote(thread = false) {
      if (this.posting || !this.comment.trim()) return false;
      this.posting = true;
      this.commentError = '';
      let saved = false;
      const body = this.comment;
      try {
        const res = await api.post(`${this.apiBase}/${thread ? 'discussions' : 'notes'}`, { body });
        saved = true;
        this.recheckTodos();
        this.comment = '';
        this.$refs.commentEditor.clearDraft();
        if (isCommands(res)) this.showInfo(res.summary);
        if (isCommands(res) || hasCommandLine(body)) await this.refreshIssue();
        else await this.loadActivity();
      } catch (e) {
        this.commentError = e.message;
      } finally {
        this.posting = false;
      }
      return saved;
    },
    // Closing an issue blocked by open issues asks first.
    async confirmClose() {
      if (this.issue.state !== 'opened' || !this.blockedBy.length) return true;
      const n = this.blockedBy.length;
      return confirmAction({
        title: 'Close blocked issue?',
        body: `This issue is blocked by ${n} open issue${n === 1 ? '' : 's'}. Close it anyway?`,
        ok: 'Close issue',
      });
    },
    async toggleState(errorKey = 'actionError', confirmed = false) {
      if (this.toggling || (!confirmed && !(await this.confirmClose()))) return;
      this.toggling = true;
      this[errorKey] = '';
      try {
        this.issue = await api.put(this.apiBase, { state_event: this.issue.state === 'opened' ? 'close' : 'reopen' });
        this.recheckTodos();
        await this.loadActivity();
      } catch (e) {
        this[errorKey] = e.message;
      } finally {
        this.toggling = false;
      }
    },
    async commentAndToggle() {
      if (this.posting || this.toggling || !(await this.confirmClose())) return;
      const open = this.issue.state === 'opened';
      if (this.comment.trim() && !(await this.addNote())) return;
      // A /close or /reopen in the comment already did it.
      if ((this.issue.state === 'opened') === open) await this.toggleState('commentError', true);
    },
    startEdit() {
      this.draft = { title: this.issue.title, description: this.issue.description || '' };
      this.editError = '';
      this.editing = true;
    },
    cancelEdit() {
      this.$refs.descEditor.clearDraft();
      this.editing = false;
    },
    async saveEdit() {
      if (this.saving || !this.draft.title.trim()) return;
      this.saving = true;
      this.editError = '';
      try {
        this.issue = await api.put(this.apiBase, { title: this.draft.title, description: this.draft.description });
        this.$refs.descEditor.clearDraft();
        this.editing = false;
        // Quick actions in the description may have changed labels, links, state…
        if (/^\/\w/m.test(this.draft.description)) await this.refreshIssue();
        else await this.loadActivity();
      } catch (e) {
        this.editError = e.message;
      } finally {
        this.saving = false;
      }
    },
    async toggleTask({ index, checked, box }) {
      this.actionError = '';
      try {
        this.issue = await api.post(this.internalApi('/toggle_task'), { index, checked });
        this.loadActivity();
      } catch (e) {
        box.checked = !checked;
        this.actionError = e.message;
      }
    },
    onUpdated(issue) {
      this.issue = issue;
      this.loadActivity();
    },
    async remove() {
      if (!(await confirmAction({ title: 'Delete issue', body: 'This issue will be permanently deleted. This cannot be undone.', ok: 'Delete issue' }))) return;
      try {
        await api.del(this.apiBase);
        this.$router.push(projectUrl(this.project, '/-/issues')).catch(() => {});
      } catch (e) {
        this.actionError = e.message;
      }
    },
  },
};
</script>
