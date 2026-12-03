<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="!mr && !error" size="md" class="gl-my-5" />
    <template v-if="mr">
      <div class="gl-mb-3 gl-flex gl-flex-wrap gl-items-start gl-gap-3">
        <h1 class="gl-m-0 gl-min-w-0 gl-grow gl-text-size-h1">{{ mr.title }}</h1>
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
        <router-link :to="branchUrl(mr.source_branch)" class="gl-font-monospace">{{ mr.source_branch }}</router-link>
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
                <markdown-editor v-model="draft.description" :project="project" :rows="10" @submit="saveEdit" />
              </gl-form-group>
              <div class="gl-mb-5 gl-flex gl-gap-2">
                <gl-button variant="confirm" :loading="saving" :disabled="!draft.title.trim()" @click="saveEdit">Save changes</gl-button>
                <gl-button @click="editing = false">Cancel</gl-button>
              </div>
            </template>
            <div v-else class="gl-mb-5">
              <markdown-view v-if="mr.description" :text="mr.description" :html="mr.description_html || null" :project-path="project.path_with_namespace" />
              <p v-else class="gl-text-subtle">No description.</p>
            </div>

            <merge-widget :key="mr.sha + mr.state + mr.detailed_merge_status" :project="project" :mr="mr" :approvals="approvals" :can-merge="level >= 30" @changed="reload" />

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
              @changed="loadDiscussions"
            />
            <div v-if="canComment" class="gl-mt-4">
              <markdown-editor v-model="comment" :project="project" @submit="addComment(false)" />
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
            <gl-loading-icon v-if="pipelines === null" size="md" class="gl-my-5" />
            <p v-else-if="!pipelines.length" class="gl-text-subtle">No pipelines for this merge request.</p>
            <ul v-else class="app-list">
              <li v-for="p in pipelines" :key="p.id" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3 last:gl-border-b-0">
                <status-badge :status="p.status" :to="url(`/-/pipelines/${p.id}`)" />
                <router-link :to="url(`/-/pipelines/${p.id}`)">#{{ p.id }}</router-link>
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
              <details class="gl-mb-4">
                <summary class="gl-cursor-pointer">{{ diffs.length }} changed files</summary>
                <ul class="gl-mt-2">
                  <li v-for="f in diffs" :key="f.new_path + f.old_path">
                    <a :href="`#diff-${f.new_path}`" class="gl-font-monospace" @click.prevent="jump(f)">{{ f.new_path }}</a>
                  </li>
                </ul>
              </details>
              <diff-file
                v-for="file in diffs"
                :key="file.new_path + file.old_path"
                :file="file"
                :project="project"
                :view-url="file.deleted_file ? null : blobUrl(file.new_path)"
                :discussions="currentDiffDiscussions"
                :can-comment="canComment && mr.state === 'opened'"
                :submit-comment="(lines, body) => addDiffComment(file, lines, body)"
              >
                <template #discussion="{ discussion }">
                  <discussion-thread
                    :discussion="discussion"
                    :project="project"
                    :mr-api="apiBase"
                    :can-reply="canComment"
                    :can-resolve="canResolve"
                    class="!gl-mb-2 gl-bg-default"
                    @changed="loadDiscussions"
                  />
                </template>
              </diff-file>
            </template>
          </template>
        </div>

        <issuable-sidebar class="gl-w-full md:gl-w-28" :project="project" :item="mr" kind="merge_requests" :can-edit="level >= 20" :labels="labels" @updated="mr = { ...mr, ...$event }" />
      </div>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import CommitList from '../../components/CommitList.vue';
import DiffFile from '../../components/DiffFile.vue';
import DiscussionThread from '../../components/DiscussionThread.vue';
import IssuableSidebar from '../../components/IssuableSidebar.vue';
import MarkdownEditor from '../../components/MarkdownEditor.vue';
import MarkdownView from '../../components/MarkdownView.vue';
import MergeWidget, { CHECKING } from '../../components/MergeWidget.vue';
import NavTabs from '../../components/NavTabs.vue';
import RefSelector from '../../components/RefSelector.vue';
import StatusBadge from '../../components/StatusBadge.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { session } from '../../session';
import { accessLevel, ACCESS, canParticipate, isActive, projectApi, projectUrl, refUrl } from '../../utils';

const DRAFT = /^\s*(\[draft\]|\(draft\)|draft:|draft\s-\s|\[wip\]|wip:)\s*/i;

export default {
  name: 'ProjectMergeRequest',
  components: {
    CommitList, DiffFile, DiscussionThread, GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlLoadingIcon, IssuableSidebar,
    MarkdownEditor, MarkdownView, MergeWidget, NavTabs, RefSelector, StatusBadge, TimeAgo, UserLink,
  },
  props: { project: { type: Object, required: true } },
  data: () => ({
    mr: null, approvals: null, discussions: [], labels: [], commits: null, diffs: null, pipelines: null,
    comment: '', posting: false, toggling: false, editing: false, saving: false, draft: {}, error: '', timer: null,
  }),
  computed: {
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
      return canParticipate(this.project) && !this.mr.discussion_locked;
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
    needsPolling() {
      const p = this.mr.head_pipeline;
      return this.mr.state === 'opened' && (CHECKING.includes(this.mr.detailed_merge_status) || (p && isActive(p.status)));
    },
  },
  watch: {
    iid: { handler: 'load', immediate: true },
    tab: 'loadTab',
  },
  beforeDestroy() {
    clearTimeout(this.timer);
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    branchUrl(b) {
      return refUrl(this.project, 'tree', b);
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
      this.error = '';
      try {
        await this.reload();
        document.title = `${this.mr.title} (!${this.mr.iid}) · ${this.project.name}`;
        api.all(projectApi(this.project, '/labels')).then((l) => { this.labels = l; }).catch(() => {});
        this.loadTab();
      } catch (e) {
        this.error = e.status === 404 ? 'Merge request not found.' : e.message;
      }
    },
    // Refreshes the MR, approvals and discussions; polls while mergeability or the pipeline is pending.
    async reload() {
      clearTimeout(this.timer);
      const [mr, approvals] = await Promise.all([api.get(this.apiBase), api.get(`${this.apiBase}/approvals`).catch(() => null)]);
      this.mr = mr;
      this.approvals = approvals;
      await this.loadDiscussions();
      if (this.needsPolling) this.timer = setTimeout(() => this.reload().catch(() => {}), 5000);
    },
    async loadDiscussions() {
      this.discussions = await api.all(`${this.apiBase}/discussions`);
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
      this.posting = true;
      try {
        await api.post(`${this.apiBase}/${thread ? 'discussions' : 'notes'}`, { body: this.comment });
        this.comment = '';
        await this.loadDiscussions();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.posting = false;
      }
    },
    async addDiffComment(file, lines, body) {
      const refs = this.mr.diff_refs;
      await api.post(`${this.apiBase}/discussions`, {
        body,
        position: {
          position_type: 'text',
          base_sha: refs.base_sha,
          start_sha: refs.start_sha,
          head_sha: refs.head_sha,
          old_path: file.old_path,
          new_path: file.new_path,
          old_line: lines.old_line,
          new_line: lines.new_line,
        },
      });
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
    async saveEdit() {
      this.saving = true;
      try {
        await api.put(this.apiBase, this.draft);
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
