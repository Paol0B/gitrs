<template>
  <div>
    <h1 class="gl-mt-0 gl-text-size-h1">New merge request</h1>
    <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3">
      <span class="gl-text-subtle">Source branch</span>
      <ref-selector v-model="source" :project="project" :tags="false" placeholder="Select source branch" header-text="Source branch" />
      <span class="gl-text-subtle">into</span>
      <ref-selector v-model="target" :project="project" :tags="false" placeholder="Select target branch" header-text="Target branch" />
    </div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="source && source === target" variant="warning" :dismissible="false" class="gl-mb-4">
      Source and target branch must be different.
    </gl-alert>

    <gl-form v-if="source && target && source !== target" class="gl-max-w-limited" @submit.prevent="submit">
      <gl-form-group label="Title" label-for="mr-title">
        <gl-form-input id="mr-title" v-model="title" required />
      </gl-form-group>
      <gl-form-checkbox v-model="draft" class="gl-mb-4">Mark as draft (drafts cannot be merged until marked ready)</gl-form-checkbox>
      <gl-form-group label="Description">
        <markdown-editor v-model="description" :project="project" :rows="8" placeholder="Describe the goal of the changes…" />
      </gl-form-group>
      <div class="gl-flex gl-flex-wrap gl-gap-5">
        <gl-form-group label="Assignees"><user-select v-model="assignees" :project="project" header-text="Assign to" /></gl-form-group>
        <gl-form-group label="Reviewers"><user-select v-model="reviewers" :project="project" header-text="Request review from" /></gl-form-group>
        <gl-form-group label="Labels"><label-select v-model="labels" :project="project" /></gl-form-group>
        <gl-form-group label="Milestone"><milestone-select v-model="milestone" :project="project" /></gl-form-group>
      </div>
      <gl-form-group label="Merge options">
        <gl-form-checkbox v-model="removeSource">Delete source branch when merge request is accepted</gl-form-checkbox>
        <gl-form-checkbox v-if="project.squash_option !== 'never'" v-model="squash" :disabled="project.squash_option === 'always'">
          Squash commits when merge request is accepted
        </gl-form-checkbox>
      </gl-form-group>
      <div class="gl-flex gl-gap-2">
        <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!title.trim()">Create merge request</gl-button>
        <gl-button :to="url('/-/merge_requests')">Cancel</gl-button>
      </div>
    </gl-form>

    <template v-if="compare">
      <h2 class="gl-mt-6 gl-heading-3">Commits ({{ compare.commits.length }})</h2>
      <commit-list :commits="[...compare.commits].reverse()" :project="project" />
      <h2 class="gl-heading-3">Changes ({{ compare.diffs.length }})</h2>
      <diff-file v-for="file in compare.diffs" :key="file.new_path + file.old_path" :file="file" :project="project" />
    </template>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput } from '@gitlab/ui';
import { api } from '../../api';
import CommitList from '../../components/CommitList.vue';
import DiffFile from '../../components/DiffFile.vue';
import LabelSelect from '../../components/LabelSelect.vue';
import MarkdownEditor from '../../components/MarkdownEditor.vue';
import MilestoneSelect from '../../components/MilestoneSelect.vue';
import RefSelector from '../../components/RefSelector.vue';
import UserSelect from '../../components/UserSelect.vue';
import { compact, projectApi, projectUrl } from '../../utils';

const DRAFT = /^\s*(\[draft\]|\(draft\)|draft:|draft\s-\s|\[wip\]|wip:)\s*/i;

export default {
  name: 'ProjectMergeRequestNew',
  components: { CommitList, DiffFile, GlAlert, GlButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, LabelSelect, MarkdownEditor, MilestoneSelect, RefSelector, UserSelect },
  props: { project: { type: Object, required: true } },
  data() {
    const q = this.$route.query;
    const opt = this.project.squash_option;
    return {
      source: q['merge_request[source_branch]'] || '',
      target: q['merge_request[target_branch]'] || this.project.default_branch || '',
      title: '', draft: false, description: '',
      assignees: [], reviewers: [], labels: [], milestone: null,
      removeSource: Boolean(this.project.remove_source_branch_after_merge),
      squash: opt === 'always' || opt === 'default_on',
      compare: null, saving: false, error: '',
    };
  },
  watch: {
    source: 'loadCompare',
    target: 'loadCompare',
    title(v) {
      if (DRAFT.test(v)) {
        this.title = v.replace(DRAFT, '');
        this.draft = true;
      }
    },
  },
  created() {
    this.loadCompare();
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    async loadCompare() {
      this.compare = null;
      if (!this.source || !this.target || this.source === this.target) return;
      try {
        const c = await api.get(projectApi(this.project, '/repository/compare'), { from: this.target, to: this.source, straight: false });
        this.compare = Object.freeze(c);
        const commits = c.commits;
        this.title = commits.length === 1 ? commits[0].title : this.source.replace(/[-_/]+/g, ' ').replace(/^./, (x) => x.toUpperCase());
        if (commits.length === 1 && !this.description) this.description = commits[0].message.split('\n').slice(1).join('\n').trim();
      } catch (e) {
        this.error = e.message;
      }
    },
    async submit() {
      this.saving = true;
      this.error = '';
      try {
        const body = compact({
          source_branch: this.source,
          target_branch: this.target,
          title: `${this.draft ? 'Draft: ' : ''}${this.title.trim()}`,
          description: this.description,
          assignee_ids: this.assignees.length ? this.assignees.map((u) => u.id) : null,
          reviewer_ids: this.reviewers.length ? this.reviewers.map((u) => u.id) : null,
          labels: this.labels.join(','),
          milestone_id: this.milestone && this.milestone.id,
        });
        body.remove_source_branch = this.removeSource;
        body.squash = this.project.squash_option === 'never' ? false : this.squash;
        const mr = await api.post(projectApi(this.project, '/merge_requests'), body);
        this.$router.push(this.url(`/-/merge_requests/${mr.iid}`)).catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
