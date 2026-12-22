<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="info" variant="info" class="app-toast" @dismiss="info = ''">{{ info }}</gl-alert>
    <gl-loading-icon v-if="!mr && !error" size="md" class="gl-my-5" />
    <template v-if="mr">
      <div class="gl-mb-3 gl-flex gl-flex-wrap gl-items-start gl-gap-3">
        <h1 class="gl-m-0 gl-min-w-0 gl-grow gl-text-size-h1 gl-wrap-anywhere">{{ mr.title }}</h1>
        <template v-if="canEdit && !editing">
          <gl-button v-if="mr.state === 'opened'" @click="toggleDraft">{{ mr.draft ? 'Mark as ready' : 'Mark as draft' }}</gl-button>
          <gl-button @click="startEdit">Edit</gl-button>
          <gl-button v-if="mr.state !== 'merged'" :loading="toggling" @click="toggleState">{{ mr.state === 'opened' ? 'Close' : 'Reopen' }}</gl-button>
          <gl-button v-if="level >= 50" variant="danger" category="secondary" @click="remove">Delete</gl-button>
        </template>
      </div>
      <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-2 gl-text-subtle">
        <gl-badge :variant="stateBadge.variant" :icon="stateBadge.icon">{{ stateBadge.text }}</gl-badge>
        <gl-badge v-if="mr.draft" variant="warning">Draft</gl-badge>
        <span>!{{ mr.iid }} ·</span>
        <user-link :user="mr.author" :size="16" />
        <span>requested to merge</span>
        <span v-if="fromFork && !sourceProject" class="gl-font-monospace">{{ mr.source_branch }}</span>
        <router-link v-else :to="branchUrl(mr.source_branch, sourceProject)" class="gl-font-monospace">
          {{ fromFork ? `${sourceProject.path_with_namespace}:` : '' }}{{ mr.source_branch }}
        </router-link>
        <span>into</span>
        <router-link :to="branchUrl(mr.target_branch)" class="gl-font-monospace">{{ mr.target_branch }}</router-link>
        <span>· <time-ago :date="mr.created_at" /></span>
      </div>

      <nav-tabs :items="tabs" />

      <div class="gl-flex gl-flex-wrap gl-gap-6">
        <div class="gl-min-w-0 gl-flex-1">
          <!-- Overview -->
          <template v-if="!tab">
            <template v-if="editing">
              <gl-form-group label="Title" label-for="mr-title"><gl-form-input id="mr-title" v-model="draft.title" /></gl-form-group>
              <gl-form-group label="Target branch">
                <ref-selector v-model="draft.target_branch" :project="project" :tags="false" header-text="Target branch" />
              </gl-form-group>
              <gl-form-group label="Description">
                <markdown-editor
                  ref="descEditor"
                  v-model="draft.description"
                  :project="project"
                  :rows="10"
                  label="Description"
                  :draft-key="draftKey('description')"
                  kind="merge_requests"
                  @submit="saveEdit"
                />
              </gl-form-group>
              <div class="gl-mb-5 gl-flex gl-gap-2">
                <gl-button variant="confirm" :loading="saving" :disabled="!draft.title.trim()" @click="saveEdit">Save changes</gl-button>
                <gl-button @click="cancelEdit">Cancel</gl-button>
              </div>
            </template>
            <div v-else class="gl-mb-5">
              <markdown-view
                v-if="mr.description"
                :text="mr.description"
                :html="mr.description_html || null"
                :project-path="project.path_with_namespace"
                :tasks="canEdit"
                @toggle-task="toggleTask"
              />
              <p v-else class="gl-text-subtle">No description.</p>
              <awards-bar
                v-if="reactions.awards.length || canComment"
                class="gl-mt-4"
                :awards="reactions.awards"
                :path="`${apiBase}/award_emoji`"
                :can-award="canComment"
                @change="reactions.awards = $event; recheckTodos()"
              />
            </div>

            <merge-widget
              :key="mr.sha + mr.state + mr.detailed_merge_status"
              :project="project"
              :mr="mr"
              :approvals="approvals"
              :approval-state="approvalState"
              :can-merge="level >= 30"
              @changed="widgetChanged"
            />

            <h2 class="gl-heading-3">Activity</h2>
            <discussion-thread
              v-for="d in discussions"
              :key="d.id"
              :discussion="d"
              :project="project"
              :mr-api="apiBase"
              :can-reply="canComment"
              :can-resolve="canResolve"
              :diff-refs="mr.diff_refs"
              :diffs-url="url(`/-/merge_requests/${mr.iid}/diffs`)"
              show-position
              @changed="refreshActivity"
            />
            <p v-if="mr.discussion_locked" class="gl-mb-0 gl-mt-4 gl-flex gl-items-center gl-gap-2 gl-text-subtle">
              <gl-icon name="lock" />This merge request is locked. Only project members with at least the Reporter role can comment.
            </p>
            <div v-if="canComment" class="gl-mt-4">
              <markdown-editor ref="commentEditor" v-model="comment" :project="project" :draft-key="draftKey('comment')" kind="merge_requests" @submit="addComment(false)" />
              <div class="gl-mt-2 gl-flex gl-gap-2">
                <gl-button variant="confirm" :loading="posting" :disabled="!comment.trim()" @click="addComment(false)">Comment</gl-button>
                <gl-button :loading="posting" :disabled="!comment.trim()" @click="addComment(true)">Start thread</gl-button>
              </div>
            </div>
          </template>

          <!-- Commits -->
          <template v-else-if="tab === 'commits'">
            <gl-loading-icon v-if="commits === null" size="md" class="gl-my-5" />
            <commit-list v-else :commits="commits" :project="project" />
          </template>

          <!-- Pipelines -->
          <template v-else-if="tab === 'pipelines'">
            <div v-if="level >= 30 && mr.state === 'opened'" class="gl-mb-4 gl-flex gl-justify-end">
              <gl-button variant="confirm" :loading="runningPipeline" @click="runPipeline">Run pipeline</gl-button>
            </div>
            <gl-loading-icon v-if="pipelines === null" size="md" class="gl-my-5" />
            <p v-else-if="!pipelines.length" class="gl-text-subtle">No pipelines for this merge request.</p>
            <ul v-else class="app-list">
              <li v-for="p in pipelines" :key="p.id" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3 last:gl-border-b-0">
                <status-badge :status="p.status" :to="url(`/-/pipelines/${p.id}`)" />
                <router-link :to="url(`/-/pipelines/${p.id}`)">#{{ p.id }}</router-link>
                <gl-badge v-if="p.source === 'merge_request_event'" variant="info">merge request</gl-badge>
                <span class="gl-font-monospace">{{ p.ref }}</span>
                <router-link :to="url(`/-/commit/${p.sha}`)" class="gl-font-monospace">{{ p.sha.slice(0, 8) }}</router-link>
                <span class="gl-text-subtle"><time-ago :date="p.created_at" /></span>
              </li>
            </ul>
          </template>

          <!-- Changes -->
          <template v-else-if="tab === 'diffs'">
            <gl-loading-icon v-if="diffs === null" size="md" class="gl-my-5" />
            <template v-else>
              <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-start gl-gap-4">
                <details class="gl-grow">
                  <summary class="gl-cursor-pointer">{{ diffs.length }} changed files</summary>
                  <ul class="gl-mt-2">
                    <li v-for="f in diffs" :key="f.new_path + f.old_path">
                      <a :href="`#diff-${f.new_path}`" class="gl-font-monospace" @click.prevent="jump(f)">{{ f.new_path }}</a>
                    </li>
                  </ul>
                </details>
                <span class="gl-text-subtle">{{ viewedN }} of {{ diffs.length }} files viewed</span>
              </div>
              <diff-file
                v-for="file in diffs"
                :key="file.new_path + file.old_path"
                :file="file"
                :project="project"
                :view-url="file.deleted_file ? null : blobUrl(file.new_path)"
                :discussions="diffThreads"
                :can-comment="canComment && mr.state === 'opened'"
                :submit-comment="(lines, body) => addDiffComment(file, lines, body)"
                :submit-draft="(lines, body) => addDraft({ note: body, position: diffPosition(file, lines) })"
                :reviewing="drafts.length > 0"
                suggestions
                :viewed="viewed.includes(viewedKey(file))"
                @viewed="markViewed(file, $event)"
              >
                <template #discussion="{ discussion }">
                  <draft-note v-if="discussion.draft" :draft="discussion.draft" :project="project" :mr-api="apiBase" @changed="loadDrafts" />
                  <discussion-thread
                    v-else
                    :discussion="discussion"
                    :project="project"
                    :mr-api="apiBase"
                    :can-reply="canComment"
                    :can-resolve="canResolve"
                    :add-draft="canComment ? (id, note) => addDraft({ note, in_reply_to_discussion_id: id }) : null"
                    :reviewing="drafts.length > 0"
                    :drafts="drafts.filter((d) => d.discussion_id === discussion.id)"
                    class="!gl-mb-2 gl-bg-default"
                    @changed="refreshActivity"
                    @drafts-changed="loadDrafts"
                  />
                </template>
              </diff-file>
            </template>
          </template>
        </div>

        <issuable-sidebar ref="sidebar" class="gl-w-full md:gl-w-28" :project="project" :item="mr" kind="merge_requests" :can-edit="level >= 20" :labels="labels" @updated="mr = { ...mr, ...$event }; loadDiscussions()" />
      </div>

      <div
        v-if="drafts.length"
        class="gl-sticky gl-bottom-0 gl-z-2 gl-mt-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-bg-default gl-px-4 gl-py-3 gl-shadow-md"
      >
        <gl-icon name="comment-dots" />
        <span>{{ drafts.length }} pending comment{{ drafts.length > 1 ? 's' : '' }}</span>
        <div class="gl-grow"></div>
        <gl-button variant="confirm" @click="reviewError = ''; reviewOpen = true">Submit review</gl-button>
      </div>
      <gl-modal
        v-model="reviewOpen"
        modal-id="submit-review"
        title="Submit your review"
        :action-primary="{ text: 'Submit review', attributes: { variant: 'confirm', loading: submitting } }"
        :action-cancel="{ text: 'Cancel' }"
        @primary.prevent="submitReview"
      >
        <gl-alert v-if="reviewError" variant="danger" class="gl-mb-4" @dismiss="reviewError = ''">{{ reviewError }}</gl-alert>
        <p>Your {{ drafts.length }} pending comment{{ drafts.length > 1 ? 's' : '' }} will be published.</p>
        <gl-form-group label="Summary (optional)">
          <markdown-editor v-if="reviewOpen" v-model="review.summary" :project="project" :rows="4" label="Summary" placeholder="Write a summary…" kind="merge_requests" @submit="submitReview" />
        </gl-form-group>
        <gl-form-group label="Review outcome">
          <gl-form-radio-group v-model="review.outcome" :options="outcomes" stacked />
        </gl-form-group>
      </gl-modal>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlFormRadioGroup, GlIcon, GlLoadingIcon, GlModal } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import AwardsBar from '../../components/AwardsBar.vue';
import CommitList from '../../components/CommitList.vue';
import DiffFile from '../../components/DiffFile.vue';
import DiscussionThread from '../../components/DiscussionThread.vue';
import DraftNote from '../../components/DraftNote.vue';
import IssuableSidebar from '../../components/IssuableSidebar.vue';
import MarkdownEditor from '../../components/MarkdownEditor.vue';
import MarkdownView from '../../components/MarkdownView.vue';
import MergeWidget, { CHECKING } from '../../components/MergeWidget.vue';
import NavTabs from '../../components/NavTabs.vue';
import RefSelector from '../../components/RefSelector.vue';
import StatusBadge from '../../components/StatusBadge.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { setViewed, viewedCount, viewedFileKey } from '../../review';
import { privateKey, session, VIEWED } from '../../session';
import { accessLevel, ACCESS, canParticipate, compact, isActive, projectApi, projectUrl, refUrl } from '../../utils';

const DRAFT = /^\s*(\[draft\]|\(draft\)|draft:|draft\s-\s|\[wip\]|wip:)\s*/i;
// A notes/discussions POST whose body held only quick actions: 202 with their summary, no note.
const isCommands = (res) => Boolean(res && Array.isArray(res.summary) && !res.id);
// Comments mixing text and quick actions get a normal 201: reload the MR when a line looks like one.
const hasCommandLine = (body) => /^\/\w/m.test(body || '');

export default {
  name: 'ProjectMergeRequest',
  components: {
    AwardsBar, CommitList, DiffFile, DiscussionThread, DraftNote, GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlFormRadioGroup, GlIcon, GlLoadingIcon, GlModal, IssuableSidebar,
    MarkdownEditor, MarkdownView, MergeWidget, NavTabs, RefSelector, StatusBadge, TimeAgo, UserLink,
  },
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
        suggestions: {
          batch: this.batch, // {ids}: read through the reactive object so batch changes re-render
          get open() {
            return vm.mr.state === 'opened';
          },
          get canApply() {
            return vm.level >= ACCESS.DEVELOPER;
          },
          apply: (ids, message) => vm.applySuggestions(ids, message),
        },
      },
    };
  },
  props: { project: { type: Object, required: true } },
  data: () => ({
    mr: null, approvals: null, approvalState: null, discussions: [], labels: [], commits: null, diffs: null, pipelines: null, reactions: { awards: [], notes: {} },
    comment: '', posting: false, toggling: false, editing: false, saving: false, draft: {}, error: '', info: '', infoTimer: null, timer: null,
    drafts: [], batch: { ids: [] }, viewed: [], runningPipeline: false,
    reviewOpen: false, review: { summary: '', outcome: 'comment' }, submitting: false, reviewError: '', sourceProject: null,
  }),
  computed: {
    fromFork() {
      return this.mr.source_project_id !== this.mr.project_id;
    },
    iid() {
      return this.$route.params.iid;
    },
    tab() {
      return this.$route.params.tab || '';
    },
    apiBase() {
      return projectApi(this.project, `/merge_requests/${this.iid}`);
    },
    level() {
      return accessLevel(this.project);
    },
    isAuthor() {
      return Boolean(session.user && this.mr.author && session.user.id === this.mr.author.id);
    },
    canEdit() {
      return this.level >= ACCESS.DEVELOPER || this.isAuthor;
    },
    canComment() {
      // Locked discussions stay open to Reporter+, as the API allows.
      return canParticipate(this.project) && (!this.mr.discussion_locked || this.level >= ACCESS.REPORTER);
    },
    canResolve() {
      return this.level >= ACCESS.DEVELOPER || this.isAuthor;
    },
    tabs() {
      const base = this.url(`/-/merge_requests/${this.iid}`);
      return [
        { text: 'Overview', to: base, count: this.discussions.filter((d) => !d.notes[0].system).length },
        { text: 'Commits', to: `${base}/commits`, count: this.commits ? this.commits.length : undefined },
        { text: 'Pipelines', to: `${base}/pipelines`, count: this.pipelines ? this.pipelines.length : undefined },
        { text: 'Changes', to: `${base}/diffs`, count: this.mr.changes_count || undefined },
      ];
    },
    stateBadge() {
      return {
        opened: { variant: 'success', icon: 'merge-request-open', text: 'Open' },
        merged: { variant: 'info', icon: 'merge', text: 'Merged' },
        closed: { variant: 'danger', icon: 'merge-request-close', text: 'Closed' },
        locked: { variant: 'warning', icon: 'lock', text: 'Locked' },
      }[this.mr.state] || { variant: 'neutral', icon: 'merge-request', text: this.mr.state };
    },
    // Diff threads anchored to the current diff version (outdated ones only show in Overview).
    currentDiffDiscussions() {
      const head = this.mr.diff_refs && this.mr.diff_refs.head_sha;
      return this.discussions.filter((d) => {
        const pos = d.notes[0].position;
        return pos && pos.head_sha === head;
      });
    },
    // Diff threads plus the user's pending diff comments (as {draft} pseudo-threads) of the current version.
    diffThreads() {
      const head = this.mr.diff_refs && this.mr.diff_refs.head_sha;
      const pending = this.drafts
        .filter((d) => d.position && !d.discussion_id && d.position.head_sha === head)
        .map((d) => ({ id: `draft-${d.id}`, draft: d, notes: [{ position: d.position }] }));
      return [...this.currentDiffDiscussions, ...pending];
    },
    viewedN() {
      return viewedCount((this.diffs || []).map(this.viewedKey), this.viewed);
    },
    outcomes() {
      const a = this.approvals;
      return [
        { value: 'comment', text: 'Comment: general feedback without an explicit approval' },
        { value: 'approve', text: 'Approve: feedback and approval of the changes', disabled: !(a && a.user_can_approve && !a.user_has_approved) },
        { value: 'request_changes', text: 'Request changes: feedback that should be addressed before merging' },
      ];
    },
    needsPolling() {
      const p = this.mr.head_pipeline;
      return this.mr.state === 'opened' && (this.mr.rebase_in_progress || CHECKING.includes(this.mr.detailed_merge_status) || (p && isActive(p.status)));
    },
  },
  watch: {
    iid: { handler: 'load', immediate: true },
    tab: 'loadTab',
  },
  beforeDestroy() {
    clearTimeout(this.timer);
    clearTimeout(this.infoTimer);
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    internalApi(s) {
      return `/-/projects/${this.project.id}/merge_requests/${this.iid}${s}`;
    },
    draftKey(field) {
      return `${this.project.id}:merge_requests:${this.iid}:${field}`;
    },
    showInfo(summary) {
      this.info = summary.length ? summary.join(' ') : 'Commands applied.';
      clearTimeout(this.infoTimer);
      this.infoTimer = setTimeout(() => {
        this.info = '';
      }, 8000);
    },
    // Commenting and reacting mark the user's todos on the MR as done on the server.
    recheckTodos() {
      this.$refs.sidebar?.loadTodos();
    },
    refreshActivity(res, body) {
      this.recheckTodos();
      if (isCommands(res)) this.showInfo(res.summary);
      if (isCommands(res) || hasCommandLine(body)) {
        this.reload().catch((e) => {
          this.error = e.message;
        });
      } else this.loadDiscussions();
    },
    branchUrl(b, project) {
      return refUrl(project || this.project, 'tree', b);
    },
    blobUrl(path) {
      return refUrl(this.project, 'blob', this.mr.diff_refs ? this.mr.diff_refs.head_sha : this.mr.source_branch, path);
    },
    jump(f) {
      document.getElementById(`diff-${f.new_path}`)?.scrollIntoView();
    },
    async load() {
      this.mr = null;
      this.commits = null;
      this.diffs = null;
      this.pipelines = null;
      this.drafts = [];
      this.batch.ids = [];
      this.error = '';
      try {
        await this.reload();
        document.title = `${this.mr.title} (!${this.mr.iid}) · ${this.project.name}`;
        // The notes render after the router tried to scroll to #note_<id>.
        if (/^#note_\d+$/.test(this.$route.hash)) this.$nextTick(() => document.getElementById(this.$route.hash.slice(1))?.scrollIntoView({ block: 'center' }));
        api.all(projectApi(this.project, '/labels')).then((l) => { this.labels = l; }).catch(() => {});
        // Source shown as <fork path>:<branch>; a deleted or hidden fork leaves the plain name.
        if (this.fromFork) api.get(projectApi({ id: this.mr.source_project_id })).then((p) => { this.sourceProject = p; }).catch(() => {});
        this.viewed = this.readViewed();
        this.loadDrafts();
        this.loadTab();
      } catch (e) {
        this.error = e.status === 404 ? 'Merge request not found.' : e.message;
      }
    },
    // Refreshes the MR, approvals and discussions; polls while mergeability or the pipeline is pending.
    async reload() {
      clearTimeout(this.timer);
      const [mr, approvals, approvalState] = await Promise.all([
        api.get(this.apiBase),
        api.get(`${this.apiBase}/approvals`).catch(() => null),
        api.get(`${this.apiBase}/approval_state`).catch(() => null),
      ]);
      this.mr = mr;
      this.approvals = approvals;
      this.approvalState = approvalState;
      await this.loadDiscussions();
      if (this.needsPolling) this.timer = setTimeout(() => this.reload().catch(() => {}), mr.rebase_in_progress ? 2000 : 5000);
    },
    // The current user's pending review comments (only their author sees them).
    async loadDrafts() {
      if (!session.user || !this.canComment) return;
      try {
        this.drafts = await api.get(`${this.apiBase}/draft_notes`);
      } catch (e) {
        this.error = e.message;
      }
    },
    // Approving from the widget also changes the user's reviewer state.
    async widgetChanged() {
      try {
        await this.reload();
        this.$refs.sidebar?.loadReviewers();
      } catch (e) {
        this.error = e.message;
      }
    },
    // The first draft moves the user's reviewer state to "review started".
    async addDraft(body) {
      await api.post(`${this.apiBase}/draft_notes`, body);
      await this.loadDrafts();
      this.$refs.sidebar?.loadReviewers();
    },
    async submitReview() {
      if (this.submitting) return;
      this.submitting = true;
      this.reviewError = '';
      try {
        await api.post(this.internalApi('/review'), compact({ summary: this.review.summary.trim(), outcome: this.review.outcome }));
        this.reviewOpen = false;
        this.review = { summary: '', outcome: 'comment' };
        this.drafts = [];
        this.recheckTodos();
        this.$refs.sidebar?.loadReviewers();
        await this.reload();
      } catch (e) {
        this.reviewError = e.message;
      } finally {
        this.submitting = false;
      }
    },
    async applySuggestions(ids, message) {
      const body = message ? { commit_message: message } : {};
      if (ids.length === 1) await api.put(`/suggestions/${ids[0]}/apply`, body);
      else await api.put('/suggestions/batch_apply', { ...body, ids });
      this.batch.ids = [];
      this.diffs = null;
      this.commits = null;
      await this.reload();
      this.loadTab();
    },
    async runPipeline() {
      this.runningPipeline = true;
      try {
        await api.post(`${this.apiBase}/pipelines`);
        this.pipelines = await api.get(`${this.apiBase}/pipelines`);
        await this.reload();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.runningPipeline = false;
      }
    },
    viewedKey(file) {
      return viewedFileKey(file, this.mr.diff_refs ? this.mr.diff_refs.head_sha : '');
    },
    viewedStorageKey() {
      return privateKey(VIEWED, `${this.project.id}:${this.iid}`);
    },
    readViewed() {
      try {
        return JSON.parse(localStorage.getItem(this.viewedStorageKey()) || '[]');
      } catch {
        return []; // storage disabled or corrupt
      }
    },
    markViewed(file, on) {
      this.viewed = setViewed(this.viewed, this.viewedKey(file), on, this.diffs.map(this.viewedKey));
      try {
        localStorage.setItem(this.viewedStorageKey(), JSON.stringify(this.viewed));
      } catch {
        // storage full or disabled: kept until reload
      }
    },
    // Discussions and every reaction of the page.
    async loadDiscussions() {
      const [discussions, reactions] = await Promise.all([
        api.all(`${this.apiBase}/discussions`),
        api.get(this.internalApi('/reactions')).catch(() => null),
      ]);
      this.discussions = discussions;
      if (reactions) {
        this.reactions.awards = reactions.awards;
        this.reactions.notes = reactions.notes;
      }
    },
    async loadTab() {
      if (!this.mr) return;
      try {
        if (this.tab === 'commits' && this.commits === null) this.commits = await api.all(`${this.apiBase}/commits`);
        if (this.tab === 'diffs' && this.diffs === null) this.diffs = Object.freeze(await api.all(`${this.apiBase}/diffs`, {}, 300));
        if (this.tab === 'pipelines' && this.pipelines === null) this.pipelines = await api.get(`${this.apiBase}/pipelines`);
      } catch (e) {
        this.error = e.message;
      }
    },
    async addComment(thread) {
      if (this.posting || !this.comment.trim()) return;
      this.posting = true;
      try {
        const body = this.comment;
        const res = await api.post(`${this.apiBase}/${thread ? 'discussions' : 'notes'}`, { body, merge_request_diff_head_sha: this.mr.sha });
        this.comment = '';
        this.$refs.commentEditor.clearDraft();
        this.recheckTodos();
        if (isCommands(res)) this.showInfo(res.summary);
        if (isCommands(res) || hasCommandLine(body)) await this.reload();
        else await this.loadDiscussions();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.posting = false;
      }
    },
    diffPosition(file, lines) {
      const refs = this.mr.diff_refs;
      return {
        position_type: 'text',
        base_sha: refs.base_sha,
        start_sha: refs.start_sha,
        head_sha: refs.head_sha,
        old_path: file.old_path,
        new_path: file.new_path,
        old_line: lines.old_line,
        new_line: lines.new_line,
      };
    },
    async addDiffComment(file, lines, body) {
      await api.post(`${this.apiBase}/discussions`, { body, position: this.diffPosition(file, lines) });
      await this.loadDiscussions();
    },
    async toggleState() {
      this.toggling = true;
      try {
        await api.put(this.apiBase, { state_event: this.mr.state === 'opened' ? 'close' : 'reopen' });
        await this.reload();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.toggling = false;
      }
    },
    async toggleDraft() {
      const bare = this.mr.title.replace(DRAFT, '');
      try {
        await api.put(this.apiBase, { title: this.mr.draft ? bare : `Draft: ${bare}` });
        await this.reload();
      } catch (e) {
        this.error = e.message;
      }
    },
    startEdit() {
      this.draft = { title: this.mr.title, description: this.mr.description || '', target_branch: this.mr.target_branch };
      this.editing = true;
    },
    cancelEdit() {
      this.$refs.descEditor.clearDraft();
      this.editing = false;
    },
    async saveEdit() {
      if (this.saving || !this.draft.title.trim()) return;
      this.saving = true;
      try {
        await api.put(this.apiBase, this.draft);
        this.$refs.descEditor.clearDraft();
        this.editing = false;
        this.diffs = null;
        this.commits = null;
        await this.reload();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
    // The response is the list form of the MR (no diff refs, pipeline…): only its description is taken.
    async toggleTask({ index, checked, box }) {
      try {
        const res = await api.post(this.internalApi('/toggle_task'), { index, checked });
        this.mr = { ...this.mr, description: res.description, description_html: res.description_html, task_completion_status: res.task_completion_status };
        this.loadDiscussions();
      } catch (e) {
        box.checked = !checked;
        this.error = e.message;
      }
    },
    async remove() {
      if (!(await confirmAction({ title: 'Delete merge request', body: 'This merge request will be permanently deleted. This cannot be undone.', ok: 'Delete merge request' }))) return;
      try {
        await api.del(this.apiBase);
        this.$router.push(this.url('/-/merge_requests')).catch(() => {});
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
