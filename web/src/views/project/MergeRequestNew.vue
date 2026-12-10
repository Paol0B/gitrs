<template>
  <div>
    <h1 class="gl-mt-0 gl-text-size-h1">New merge request</h1>
    <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3">
      <span class="gl-text-subtle">Source branch</span>
      <ref-selector v-model="source" :project="project" :tags="false" placeholder="Select source branch" header-text="Source branch" />
      <span class="gl-text-subtle">into</span>
      <gl-collapsible-listbox
        v-if="project.forked_from_project"
        v-model="targetProjectId"
        :items="targetProjects"
        :toggle-text="targetProject.path_with_namespace"
        header-text="Target project"
        icon="project"
      />
      <ref-selector :key="targetProject.id" v-model="target" :project="targetProject" :tags="false" placeholder="Select target branch" header-text="Target branch" />
    </div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="sameBranch" variant="warning" :dismissible="false" class="gl-mb-4">
      Source and target branch must be different.
    </gl-alert>

    <gl-form v-if="source && target && !sameBranch" class="gl-max-w-limited" @submit.prevent="submit">
      <gl-form-group label="Title" label-for="mr-title">
        <gl-form-input id="mr-title" v-model="title" required />
      </gl-form-group>
      <gl-form-checkbox v-model="draft" class="gl-mb-4">Mark as draft (drafts cannot be merged until marked ready)</gl-form-checkbox>
      <gl-form-group v-if="templates.length" label="Description template">
        <gl-collapsible-listbox
          :items="templates.map((t) => ({ value: t.name, text: t.name }))"
          :selected="template"
          :toggle-text="template || 'Choose a template'"
          header-text="Choose a template"
          @select="applyTemplate($event)"
        />
      </gl-form-group>
      <gl-form-group label="Description">
        <markdown-editor
          ref="editor"
          v-model="description"
          :project="targetProject"
          :rows="8"
          label="Description"
          placeholder="Describe the goal of the changes…"
          :draft-key="$route.query.issuable_template ? null : `${project.id}:merge_requests:new:description`"
          kind="merge_requests"
        />
      </gl-form-group>
      <!-- Keyed by the target project: assignees, labels and milestones belong to it. -->
      <div :key="targetProject.id" class="gl-flex gl-flex-wrap gl-gap-5">
        <gl-form-group label="Assignees"><user-select v-model="assignees" :project="targetProject" header-text="Assign to" /></gl-form-group>
        <gl-form-group label="Reviewers"><user-select v-model="reviewers" :project="targetProject" header-text="Request review from" /></gl-form-group>
        <gl-form-group label="Labels"><label-select v-model="labels" :project="targetProject" /></gl-form-group>
        <gl-form-group label="Milestone"><milestone-select v-model="milestone" :project="targetProject" /></gl-form-group>
      </div>
      <gl-form-group label="Merge options">
        <gl-form-checkbox v-if="crossProject" v-model="allowCollaboration">
          Allow commits from members who can merge to the target branch
        </gl-form-checkbox>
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
      <p v-if="crossProject" class="gl-mb-0 gl-mt-6 gl-text-subtle">Compared with this project's copy of <code>{{ target }}</code>.</p>
      <h2 class="gl-mt-6 gl-heading-3">Commits ({{ compare.commits.length }})</h2>
      <commit-list :commits="[...compare.commits].reverse()" :project="project" />
      <h2 class="gl-heading-3">Changes ({{ compare.diffs.length }})</h2>
      <diff-file v-for="file in compare.diffs" :key="file.new_path + file.old_path" :file="file" :project="project" />
    </template>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlCollapsibleListbox, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import CommitList from '../../components/CommitList.vue';
import DiffFile from '../../components/DiffFile.vue';
import LabelSelect from '../../components/LabelSelect.vue';
import MarkdownEditor from '../../components/MarkdownEditor.vue';
import MilestoneSelect from '../../components/MilestoneSelect.vue';
import RefSelector from '../../components/RefSelector.vue';
import UserSelect from '../../components/UserSelect.vue';
import { compact, localPath, projectApi, projectUrl } from '../../utils';

const DRAFT = /^\s*(\[draft\]|\(draft\)|draft:|draft\s-\s|\[wip\]|wip:)\s*/i;

export default {
  name: 'ProjectMergeRequestNew',
  components: { CommitList, DiffFile, GlAlert, GlButton, GlCollapsibleListbox, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, LabelSelect, MarkdownEditor, MilestoneSelect, RefSelector, UserSelect },
  props: { project: { type: Object, required: true } },
  data() {
    const q = this.$route.query;
    const opt = this.project.squash_option;
    const upstream = this.project.forked_from_project;
    return {
      targetProjectId: upstream && this.project.mr_default_target_self === false ? upstream.id : this.project.id,
      targetProject: this.project, allowCollaboration: false,
      source: q['merge_request[source_branch]'] || '',
      target: q['merge_request[target_branch]'] || this.project.default_branch || '',
      title: '', draft: false, description: '',
      assignees: [], reviewers: [], labels: [], milestone: null,
      removeSource: Boolean(this.project.remove_source_branch_after_merge),
      squash: opt === 'always' || opt === 'default_on',
      compare: null, saving: false, error: '', templates: [], template: null,
    };
  },
  computed: {
    crossProject() {
      return this.targetProject.id !== this.project.id;
    },
    sameBranch() {
      return !this.crossProject && Boolean(this.source) && this.source === this.target;
    },
    // A fork can target itself or the project it was forked from.
    targetProjects() {
      return [this.project, this.project.forked_from_project].map((p) => ({ value: p.id, text: p.path_with_namespace }));
    },
  },
  watch: {
    source: 'loadCompare',
    target: 'loadCompare',
    targetProject: 'loadCompare',
    targetProjectId: { handler: 'loadTargetProject', immediate: true },
    title(v) {
      if (DRAFT.test(v)) {
        this.title = v.replace(DRAFT, '');
        this.draft = true;
      }
    },
  },
  created() {
    this.loadCompare();
    if (this.targetProjectId === this.project.id) this.loadTemplates(); // else once the target is loaded
  },
  methods: {
    // The target's own JSON: forked_from_project has no default branch or permissions.
    async loadTargetProject(id) {
      if (id === this.targetProject.id) return;
      try {
        const p = id === this.project.id ? this.project : await api.get(projectApi({ id }));
        if (id !== this.targetProjectId) return;
        this.targetProject = p;
        this.target = p.default_branch || '';
        this.assignees = [];
        this.reviewers = [];
        this.labels = [];
        this.milestone = null;
        this.loadTemplates();
      } catch (e) {
        this.error = e.message;
      }
    },
    async loadTemplates() {
      try {
        this.templates = await api.get(projectApi(this.targetProject, '/templates/merge_requests'));
      } catch {
        return; // no templates: no picker
      }
      const has = (n) => this.templates.some((t) => t.name === n);
      const wanted = this.$route.query.issuable_template;
      if (has(wanted)) this.applyTemplate(wanted, true);
      else if (!this.description && has('Default')) this.applyTemplate('Default', true);
    },
    async applyTemplate(name, auto = false) {
      if (!auto && this.description.trim()
        && !(await confirmAction({ title: 'Apply template?', body: 'Applying a template replaces the current description.', ok: 'Apply template', danger: false }))) return;
      try {
        const t = await api.get(projectApi(this.targetProject, `/templates/merge_requests/${encodeURIComponent(name)}`));
        if (auto && name === 'Default' && this.description) return; // typed, restored or filled from the commit meanwhile
        this.description = t.content;
        this.template = name;
      } catch (e) {
        this.error = e.message;
      }
    },
    url(s) {
      return projectUrl(this.project, s);
    },
    async loadCompare() {
      this.compare = null;
      if (!this.source || !this.target || this.sameBranch) return;
      const key = `${this.targetProject.id}:${this.target}:${this.source}`;
      try {
        // Compare works within one project: for another target this uses the fork's copy of the
        // target branch, when it has one.
        const c = await api.get(projectApi(this.project, '/repository/compare'), { from: this.target, to: this.source, straight: false });
        if (key !== `${this.targetProject.id}:${this.target}:${this.source}`) return;
        this.compare = Object.freeze(c);
        const commits = c.commits;
        this.title = commits.length === 1 ? commits[0].title : this.source.replace(/[-_/]+/g, ' ').replace(/^./, (x) => x.toUpperCase());
        if (commits.length === 1 && !this.description) this.description = commits[0].message.split('\n').slice(1).join('\n').trim();
      } catch (e) {
        if (!this.crossProject) this.error = e.message;
        else if (!this.title) this.title = this.source.replace(/[-_/]+/g, ' ').replace(/^./, (x) => x.toUpperCase());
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
        if (this.crossProject) Object.assign(body, { target_project_id: this.targetProject.id, allow_collaboration: this.allowCollaboration });
        const mr = await api.post(projectApi(this.project, '/merge_requests'), body);
        this.$refs.editor.clearDraft();
        this.$router.push(localPath(mr.web_url)).catch(() => {}); // a cross-project MR lives in the target
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
