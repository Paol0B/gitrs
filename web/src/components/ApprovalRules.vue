<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <gl-table v-else :items="rules" :fields="fields" show-empty empty-text="No approval rules." stacked="md">
      <template #cell(approvers)="{ item }">{{ ruleApprovers(item) }}</template>
      <template #cell(branches)="{ item }">{{ ruleBranches(item) }}</template>
      <template #cell(actions)="{ item }">
        <span v-if="item.rule_type === 'any_approver'" class="gl-text-sm gl-text-subtle">Set by "Required approvals"</span>
        <span v-else class="gl-inline-flex gl-gap-2">
          <gl-button size="small" icon="pencil" aria-label="Edit rule" title="Edit" @click="edit(item)" />
          <gl-button size="small" icon="remove" variant="danger" category="secondary" aria-label="Delete rule" title="Delete" @click="remove(item)" />
        </span>
      </template>
    </gl-table>
    <gl-button class="gl-mt-3" @click="edit(null)">Add approval rule</gl-button>

    <gl-modal
      v-model="open"
      modal-id="approval-rule"
      :title="form.id ? 'Edit approval rule' : 'Add approval rule'"
      :action-primary="{ text: 'Save rule', attributes: { variant: 'confirm', loading: saving, disabled: !form.name.trim() } }"
      :action-cancel="{ text: 'Cancel' }"
      @primary.prevent="save"
    >
      <gl-alert v-if="formError" variant="danger" class="gl-mb-4" @dismiss="formError = ''">{{ formError }}</gl-alert>
      <gl-form-group label="Rule name" label-for="ar-name">
        <gl-form-input id="ar-name" v-model="form.name" />
      </gl-form-group>
      <gl-form-group label="Required number of approvals" label-for="ar-required">
        <gl-form-input id="ar-required" v-model.number="form.approvals_required" type="number" min="0" class="gl-w-15" />
      </gl-form-group>
      <gl-form-group label="Approvers" description="Only these users' approvals count for the rule.">
        <user-select v-model="form.users" :project="project" header-text="Select approvers" block />
      </gl-form-group>
      <gl-form-group label="Target branches" description="Protected branches the rule applies to. None selected: all branches.">
        <gl-collapsible-listbox
          v-model="form.branchIds"
          :items="protectedBranches.map((b) => ({ value: b.id, text: b.name }))"
          :toggle-text="branchText"
          header-text="Protected branches"
          no-results-text="No protected branches"
          multiple
          block
        />
      </gl-form-group>
    </gl-modal>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlCollapsibleListbox, GlFormGroup, GlFormInput, GlLoadingIcon, GlModal, GlTable } from '@gitlab/ui';
import { api } from '../api';
import { confirmAction } from '../confirm';
import { ruleApprovers, ruleBranches } from '../review';
import { projectApi } from '../utils';
import UserSelect from './UserSelect.vue';

// Project approval rules (E3.4): list, add, edit, delete. The any_approver rule mirrors the
// "Required approvals" setting, so it is read-only here.
export default {
  name: 'ApprovalRules',
  components: { GlAlert, GlButton, GlCollapsibleListbox, GlFormGroup, GlFormInput, GlLoadingIcon, GlModal, GlTable, UserSelect },
  props: { project: { type: Object, required: true } },
  data: () => ({
    rules: [], protectedBranches: [], loading: true, error: '', open: false, saving: false, formError: '',
    form: { id: null, name: '', approvals_required: 1, users: [], branchIds: [] },
    fields: [
      { key: 'name', label: 'Rule' },
      { key: 'approvers', label: 'Approvers' },
      { key: 'branches', label: 'Target branches' },
      { key: 'approvals_required', label: 'Required' },
      { key: 'actions', label: '', tdClass: 'gl-text-right' },
    ],
  }),
  computed: {
    branchText() {
      const names = this.protectedBranches.filter((b) => this.form.branchIds.includes(b.id)).map((b) => b.name);
      return names.join(', ') || 'All branches';
    },
  },
  created() {
    this.load();
  },
  methods: {
    ruleApprovers,
    ruleBranches,
    async load() {
      this.loading = true;
      try {
        [this.rules, this.protectedBranches] = await Promise.all([
          api.get(projectApi(this.project, '/approval_rules')),
          api.all(projectApi(this.project, '/protected_branches')),
        ]);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    edit(rule) {
      this.formError = '';
      this.form = rule
        ? { id: rule.id, name: rule.name, approvals_required: rule.approvals_required, users: [...rule.users], branchIds: rule.protected_branches.map((b) => b.id) }
        : { id: null, name: '', approvals_required: 1, users: [], branchIds: [] };
      this.open = true;
    },
    async save() {
      this.saving = true;
      this.formError = '';
      const body = {
        name: this.form.name.trim(),
        approvals_required: Number(this.form.approvals_required) || 0,
        user_ids: this.form.users.map((u) => u.id),
        protected_branch_ids: this.form.branchIds,
      };
      try {
        if (this.form.id) await api.put(projectApi(this.project, `/approval_rules/${this.form.id}`), body);
        else await api.post(projectApi(this.project, '/approval_rules'), { ...body, rule_type: 'regular' });
        this.open = false;
        await this.load();
      } catch (e) {
        this.formError = e.message;
      } finally {
        this.saving = false;
      }
    },
    async remove(rule) {
      if (!(await confirmAction({ title: 'Delete approval rule', body: `Delete the approval rule "${rule.name}"?`, ok: 'Delete rule' }))) return;
      try {
        await api.del(projectApi(this.project, `/approval_rules/${rule.id}`));
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
