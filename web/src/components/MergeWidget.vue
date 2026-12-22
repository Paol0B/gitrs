<template>
  <div class="gl-mb-5 gl-rounded-base gl-border-1 gl-border-solid gl-border-default">
    <div v-if="pipeline" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3">
      <status-badge :status="pipeline.status" :to="url(`/-/pipelines/${pipeline.id}`)" />
      <span>
        Pipeline <router-link :to="url(`/-/pipelines/${pipeline.id}`)">#{{ pipeline.id }}</router-link>
        {{ pipeline.status }} for <code>{{ (pipeline.sha || '').slice(0, 8) }}</code>
      </span>
      <span v-if="pipeline.coverage" class="gl-text-subtle">Test coverage {{ pipeline.coverage }}%</span>
    </div>
    <merge-request-ci v-if="pipeline" :key="`${pipeline.id}:${pipeline.status}`" :project="project" :mr="mr" />

    <div v-if="approvals" class="gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3">
      <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-3">
        <gl-icon :name="approvals.approved ? 'check-circle' : 'approval'" :variant="approvals.approved ? 'success' : 'subtle'" />
        <span v-if="approvals.approvals_required">
          {{ approvals.approvals_left ? `Requires ${approvals.approvals_left} more approval${approvals.approvals_left > 1 ? 's' : ''}.` : 'Approved.' }}
        </span>
        <span v-else>Approval is optional.</span>
        <span v-if="approvedBy.length" class="gl-flex gl-items-center gl-gap-2">
          Approved by <user-link v-for="a in approvedBy" :key="a.user.id" :user="a.user" :show-name="false" />
        </span>
        <div class="gl-grow"></div>
        <gl-button v-if="approvals.user_has_approved" :loading="approving" @click="approve(false)">Revoke approval</gl-button>
        <gl-button v-else-if="approvals.user_can_approve" variant="confirm" category="secondary" :loading="approving" @click="approve(true)">Approve</gl-button>
      </div>
      <ul v-if="rules.length" class="gl-mb-0 gl-mt-3 gl-list-none gl-pl-0 gl-text-sm">
        <li v-for="r in rules" :key="r.key" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-py-1">
          <gl-icon :name="r.approved ? 'check-circle' : 'dash-circle'" :variant="r.approved ? 'success' : 'subtle'" :size="14" />
          <span class="gl-font-bold" :title="r.eligible">{{ r.name }}</span>
          <span class="gl-text-subtle">{{ r.progress }}</span>
          <span v-if="r.approvedBy.length" class="gl-flex gl-items-center gl-gap-1">
            <user-link v-for="u in r.approvedBy" :key="u.id" :user="u" :show-name="false" :size="16" />
          </span>
          <span v-if="r.files.length" class="gl-w-full gl-break-all gl-pl-6 gl-text-subtle">
            <code v-for="f in r.files" :key="f" class="gl-mr-2">{{ f }}</code>
          </span>
        </li>
      </ul>
    </div>

    <div class="gl-px-4 gl-py-4">
      <template v-if="mr.state === 'merged'">
        <p class="gl-mb-0 gl-flex gl-flex-wrap gl-items-center gl-gap-2">
          <gl-icon name="merge" variant="info" />
          Merged by <user-link :user="mr.merged_by || mr.merge_user" /> <time-ago :date="mr.merged_at" />
          <template v-if="mergeSha">· commit <router-link :to="url(`/-/commit/${mergeSha}`)" class="gl-font-monospace">{{ mergeSha.slice(0, 8) }}</router-link></template>
        </p>
        <template v-if="mergeSha && canMerge">
          <div class="gl-mt-3 gl-flex gl-gap-2">
            <gl-button icon="cherry-pick-commit" @click="pick = 'cherry_pick'">Cherry-pick</gl-button>
            <gl-button @click="pick = 'revert'">Revert</gl-button>
          </div>
          <cherry-pick-modal v-if="pick" :key="pick" :value="true" :project="project" :sha="mergeSha" :mode="pick" what="merge request" @input="pick = $event ? pick : null" />
        </template>
      </template>
      <template v-else-if="mr.state === 'closed'">
        <p class="gl-mb-0">
          Closed<template v-if="mr.closed_by"> by <user-link :user="mr.closed_by" /></template> <time-ago :date="mr.closed_at" />
        </p>
      </template>
      <p v-else-if="mr.rebase_in_progress" class="gl-mb-0 gl-flex gl-items-center gl-gap-2"><gl-loading-icon size="sm" />Rebase in progress…</p>
      <template v-else>
        <p class="gl-mb-3 gl-flex gl-items-center gl-gap-2" :class="mergeable ? 'gl-text-success' : ''">
          <gl-loading-icon v-if="checking" size="sm" />
          <gl-icon v-else :name="mergeable ? 'check-circle' : 'warning'" :variant="mergeable ? 'success' : 'warning'" />
          {{ statusText }}
        </p>
        <div v-if="status === 'conflict' || (status === 'need_rebase' && canMerge)" class="gl-mb-3 gl-flex gl-gap-2">
          <gl-button v-if="status === 'conflict'" :to="url(`/-/merge_requests/${mr.iid}/conflicts`)">Resolve conflicts</gl-button>
          <gl-button v-else :loading="rebasing" @click="rebase">Rebase</gl-button>
        </div>
        <template v-if="mr.merge_when_pipeline_succeeds">
          <p class="gl-mb-3 gl-flex gl-items-center gl-gap-2">
            <gl-icon name="clock" variant="info" />Set to auto-merge: merges when the pipeline succeeds.
          </p>
          <gl-button v-if="canMerge" :loading="merging" @click="cancelAutoMerge">Cancel auto-merge</gl-button>
        </template>
        <template v-else-if="canMerge">
          <div class="gl-mb-3 gl-flex gl-flex-wrap gl-gap-4">
            <gl-form-checkbox v-model="removeSource">Delete source branch</gl-form-checkbox>
            <gl-form-checkbox v-if="project.squash_option !== 'never'" v-model="squash" :disabled="project.squash_option === 'always'">
              Squash commits
            </gl-form-checkbox>
            <gl-form-checkbox v-if="project.merge_method !== 'ff'" v-model="editMessage">Edit merge commit message</gl-form-checkbox>
          </div>
          <gl-form-textarea v-if="editMessage && project.merge_method !== 'ff'" v-model="message" rows="5" class="gl-mb-3 gl-font-monospace" aria-label="Merge commit message" />
          <p v-if="project.merge_method === 'ff'" class="gl-text-sm gl-text-subtle">Fast-forward merge without a merge commit.</p>
          <div v-if="autoMergeable" class="gl-flex gl-flex-wrap gl-gap-2">
            <gl-button variant="confirm" :loading="merging" @click="merge(true)">Set to auto-merge</gl-button>
            <gl-button v-if="mergeable" :loading="merging" @click="merge(false)">Merge immediately</gl-button>
          </div>
          <gl-button v-else variant="confirm" :disabled="!mergeable" :loading="merging" @click="merge(false)">Merge</gl-button>
        </template>
        <p v-if="mr.merge_error" class="gl-mb-0 gl-mt-3 gl-text-danger">{{ mr.merge_error }}</p>
        <p v-if="error" class="gl-mb-0 gl-mt-3 gl-text-danger">{{ error }}</p>
      </template>
    </div>
  </div>
</template>

<script>
import { GlButton, GlFormCheckbox, GlFormTextarea, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../api';
import { ruleSummary } from '../review';
import { isActive, projectApi, projectUrl } from '../utils';
import CherryPickModal from './CherryPickModal.vue';
import MergeRequestCi from './MergeRequestCi.vue';
import StatusBadge from './StatusBadge.vue';
import TimeAgo from './TimeAgo.vue';
import UserLink from './UserLink.vue';

export const CHECKING = ['checking', 'unchecked', 'preparing', 'approvals_syncing'];
const MESSAGES = {
  mergeable: 'Ready to merge!',
  checking: 'Checking if the merge request can be merged…',
  unchecked: 'Checking if the merge request can be merged…',
  preparing: 'Preparing the merge request…',
  approvals_syncing: 'Synchronizing approvals…',
  not_open: 'The merge request is not open.',
  draft_status: 'Merge blocked: the merge request is a draft. Mark it as ready first.',
  discussions_not_resolved: 'Merge blocked: all threads must be resolved.',
  ci_must_pass: 'Merge blocked: the pipeline must succeed.',
  ci_still_running: 'Merge blocked: the pipeline is still running.',
  not_approved: 'Merge blocked: all required approvals must be given.',
  conflict: 'Merge blocked: the source branch has conflicts with the target branch.',
  need_rebase: 'Merge blocked: the source branch must be rebased onto the target branch.',
  broken_status: 'Merge blocked: the source branch cannot be merged (missing or broken).',
  commits_status: 'Merge blocked: the source branch has no new commits.',
  blocked_status: 'Merge blocked by another merge request.',
  merge_request_blocked: 'Merge blocked by another merge request.',
  requested_changes: 'Merge blocked: a reviewer requested changes.',
};

// Pipeline (with coverage, test summary and deployments), approvals (with the rules of
// `approvalState`) and merge controls of a merge request, or
// cherry-pick / revert once merged. Emits "changed" after actions; the page polls during a rebase.
export default {
  name: 'MergeWidget',
  components: { CherryPickModal, GlButton, GlFormCheckbox, GlFormTextarea, GlIcon, GlLoadingIcon, MergeRequestCi, StatusBadge, TimeAgo, UserLink },
  props: {
    project: { type: Object, required: true },
    mr: { type: Object, required: true },
    approvals: { type: Object, default: null },
    approvalState: { type: Object, default: null },
    canMerge: { type: Boolean, default: false },
  },
  data() {
    const opt = this.project.squash_option;
    return {
      removeSource: Boolean(this.mr.force_remove_source_branch ?? this.project.remove_source_branch_after_merge),
      squash: opt === 'always' || (opt !== 'never' && Boolean(this.mr.squash)),
      editMessage: false,
      message: `Merge branch '${this.mr.source_branch}' into '${this.mr.target_branch}'\n\n${this.mr.title}\n\nSee merge request ${this.mr.references ? this.mr.references.full : `!${this.mr.iid}`}`,
      merging: false,
      approving: false,
      rebasing: false,
      pick: null,
      error: '',
    };
  },
  computed: {
    pipeline() {
      return this.mr.head_pipeline || this.mr.pipeline || null;
    },
    approvedBy() {
      return (this.approvals && this.approvals.approved_by) || [];
    },
    rules() {
      return ((this.approvalState && this.approvalState.rules) || []).map((r) => ({
        ...ruleSummary(r),
        approvedBy: r.approved_by || [],
        files: r.file_paths || [],
        eligible: r.rule_type === 'any_approver' ? 'Any eligible user' : `Eligible approvers: ${(r.eligible_approvers || []).map((u) => `@${u.username}`).join(', ') || 'none'}`,
      }));
    },
    // Auto-merge waits for the running head pipeline (the server merges at once when none runs).
    autoMergeable() {
      return Boolean(this.pipeline && isActive(this.pipeline.status) && ['mergeable', 'ci_still_running'].includes(this.status));
    },
    status() {
      return this.mr.has_conflicts && this.mr.detailed_merge_status !== 'mergeable' ? 'conflict' : this.mr.detailed_merge_status;
    },
    checking() {
      return CHECKING.includes(this.status);
    },
    mergeable() {
      return this.status === 'mergeable';
    },
    statusText() {
      return MESSAGES[this.status] || `Merge blocked (${this.status}).`;
    },
    mergeSha() {
      return this.mr.merge_commit_sha || this.mr.squash_commit_sha || null;
    },
    base() {
      return projectApi(this.project, `/merge_requests/${this.mr.iid}`);
    },
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    async approve(yes) {
      this.approving = true;
      this.error = '';
      try {
        await api.post(`${this.base}/${yes ? 'approve' : 'unapprove'}`);
        this.$emit('changed');
      } catch (e) {
        this.error = e.message;
      } finally {
        this.approving = false;
      }
    },
    async merge(auto) {
      const body = { should_remove_source_branch: this.removeSource, squash: this.project.squash_option === 'never' ? false : this.squash };
      if (this.editMessage && this.project.merge_method !== 'ff') body.merge_commit_message = this.message;
      if (auto) body.auto_merge = true;
      // Only what this page shows: the server refuses if the source branch moved since.
      if (this.mr.sha) body.sha = this.mr.sha;
      await this.act(async () => {
        try {
          await api.put(`${this.base}/merge`, body);
        } catch (e) {
          if (!e.message.includes('SHA does not match')) throw e;
          throw new Error('The source branch has new commits. Reload the page and review them before merging.');
        }
      }, 'merging');
    },
    cancelAutoMerge() {
      return this.act(() => api.post(`${this.base}/cancel_merge_when_pipeline_succeeds`), 'merging');
    },
    rebase() {
      return this.act(() => api.put(`${this.base}/rebase`), 'rebasing');
    },
    async act(fn, flag) {
      this[flag] = true;
      this.error = '';
      try {
        await fn();
        this.$emit('changed');
      } catch (e) {
        this.error = e.message;
      } finally {
        this[flag] = false;
      }
    },
  },
};
</script>
