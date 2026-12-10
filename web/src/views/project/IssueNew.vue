<template>
  <div class="gl-max-w-limited">
    <h1 class="gl-mt-0 gl-text-size-h1">New issue</h1>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-form @submit.prevent="submit">
      <gl-form-group label="Title" label-for="title">
        <gl-form-input id="title" v-model="title" required autofocus />
      </gl-form-group>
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
          :project="project"
          :rows="10"
          label="Description"
          placeholder="Write a description…"
          :draft-key="fromUrl ? null : `${project.id}:issues:new:description`"
          kind="issues"
        />
      </gl-form-group>
      <template v-if="canManage">
        <div class="gl-flex gl-flex-wrap gl-gap-5">
          <gl-form-group label="Assignees">
            <user-select v-model="assignees" :project="project" header-text="Assign to" />
          </gl-form-group>
          <gl-form-group label="Labels">
            <label-select v-model="labels" :project="project" />
          </gl-form-group>
          <gl-form-group label="Milestone">
            <milestone-select v-model="milestone" :project="project" />
          </gl-form-group>
          <gl-form-group label="Due date" label-for="due">
            <gl-form-input id="due" v-model="dueDate" type="date" />
          </gl-form-group>
        </div>
      </template>
      <div class="gl-flex gl-gap-2">
        <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!title.trim()">Create issue</gl-button>
        <gl-button :to="cancelUrl">Cancel</gl-button>
      </div>
    </gl-form>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlCollapsibleListbox, GlForm, GlFormGroup, GlFormInput } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import LabelSelect from '../../components/LabelSelect.vue';
import MarkdownEditor from '../../components/MarkdownEditor.vue';
import MilestoneSelect from '../../components/MilestoneSelect.vue';
import UserSelect from '../../components/UserSelect.vue';
import { accessLevel, ACCESS, compact, projectApi, projectUrl } from '../../utils';

export default {
  name: 'ProjectIssueNew',
  components: { GlAlert, GlButton, GlCollapsibleListbox, GlForm, GlFormGroup, GlFormInput, LabelSelect, MarkdownEditor, MilestoneSelect, UserSelect },
  props: { project: { type: Object, required: true } },
  // Prefill precedence: URL parameters, then the saved draft, then the Default template.
  data() {
    const q = this.$route.query;
    return {
      title: q['issue[title]'] || '', description: q['issue[description]'] || '', assignees: [], labels: [], milestone: null, dueDate: '',
      saving: false, error: '', templates: [], template: null, fromUrl: Boolean(q['issue[description]'] || q.issuable_template),
    };
  },
  computed: {
    canManage() {
      return accessLevel(this.project) >= ACCESS.REPORTER;
    },
    cancelUrl() {
      return projectUrl(this.project, '/-/issues');
    },
  },
  created() {
    this.loadTemplates();
  },
  methods: {
    async loadTemplates() {
      try {
        this.templates = await api.get(projectApi(this.project, '/templates/issues'));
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
        const t = await api.get(projectApi(this.project, `/templates/issues/${encodeURIComponent(name)}`));
        if (auto && name === 'Default' && this.description) return; // typed or restored meanwhile
        this.description = t.content;
        this.template = name;
      } catch (e) {
        this.error = e.message;
      }
    },
    async submit() {
      this.saving = true;
      this.error = '';
      try {
        const body = { title: this.title.trim(), description: this.description };
        if (this.canManage) {
          Object.assign(body, compact({
            assignee_ids: this.assignees.length ? this.assignees.map((u) => u.id) : null,
            labels: this.labels.join(','),
            milestone_id: this.milestone && this.milestone.id,
            due_date: this.dueDate,
          }));
        }
        const issue = await api.post(projectApi(this.project, '/issues'), body);
        this.$refs.editor.clearDraft();
        this.$router.push(projectUrl(this.project, `/-/issues/${issue.iid}`)).catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
