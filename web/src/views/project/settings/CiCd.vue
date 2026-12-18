<template>
  <div>
    <h1 class="gl-mb-5 gl-mt-0 gl-text-size-h1">CI/CD settings</h1>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <settings-block title="Variables" expanded>
      <template #description>
        <template v-if="group">Variables are passed to every job of the projects in this group and its subgroups; a project's own variable with the same key wins.</template>
        <template v-else>Variables are passed to every job, with those of the groups above the project.</template>
        Protected variables are only exposed to pipelines on protected branches and tags;
        masked variables are hidden in job logs.
      </template>
      <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
      <gl-table v-else :items="variables" :fields="fields" show-empty empty-text="No variables." stacked="md">
        <template #cell(key)="{ item }"><code>{{ item.key }}</code></template>
        <template #cell(value)="{ item }">
          <span class="gl-font-monospace">{{ revealed[item.key] ? item.value : '*****' }}</span>
          <gl-button
            size="small"
            category="tertiary"
            :icon="revealed[item.key] ? 'eye-slash' : 'eye'"
            :aria-label="revealed[item.key] ? 'Hide value' : 'Reveal value'"
            @click="revealed = { ...revealed, [item.key]: !revealed[item.key] }"
          />
        </template>
        <template #cell(type)="{ item }">{{ item.variable_type === 'file' ? 'File' : 'Variable' }}</template>
        <template #cell(flags)="{ item }">
          <gl-badge v-if="item.protected" variant="info">Protected</gl-badge>
          <gl-badge v-if="item.masked" variant="neutral">Masked</gl-badge>
        </template>
        <template #cell(actions)="{ item }">
          <gl-button size="small" icon="pencil" :aria-label="`Edit ${item.key}`" title="Edit" @click="openForm(item)" />
          <gl-button size="small" icon="remove" variant="danger" category="secondary" :aria-label="`Delete ${item.key}`" title="Delete" @click="remove(item)" />
        </template>
      </gl-table>
      <gl-button class="gl-mt-4" icon="plus" @click="openForm(null)">Add variable</gl-button>
    </settings-block>

    <project-runners :project="project" :group="group" @project-updated="$emit('project-updated', $event)" />

    <gl-modal v-model="showForm" modal-id="variable-form" :title="editing ? 'Edit variable' : 'Add variable'" :action-primary="{ text: editing ? 'Save changes' : 'Add variable', attributes: { variant: 'confirm', loading: saving } }" :action-cancel="{ text: 'Cancel' }" @primary.prevent="save">
      <gl-form-group label="Type" label-for="var-type">
        <gl-form-select id="var-type" v-model="form.variable_type" :options="types" />
      </gl-form-group>
      <gl-form-group label="Key" label-for="var-key" description="Letters, digits and _ only.">
        <gl-form-input id="var-key" v-model="form.key" :disabled="Boolean(editing)" />
      </gl-form-group>
      <gl-form-group label="Value" label-for="var-value">
        <gl-form-textarea id="var-value" v-model="form.value" rows="3" class="gl-font-monospace" />
      </gl-form-group>
      <gl-form-checkbox v-model="form.protected">Protect variable (only protected branches and tags)</gl-form-checkbox>
      <gl-form-checkbox v-model="form.masked">Mask variable (hidden in job logs)</gl-form-checkbox>
      <p v-if="formError" class="gl-mt-3 gl-text-danger">{{ formError }}</p>
    </gl-modal>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormSelect, GlFormTextarea, GlLoadingIcon, GlModal, GlTable } from '@gitlab/ui';
import { api } from '../../../api';
import ProjectRunners from '../../../components/ProjectRunners.vue';
import SettingsBlock from '../../../components/SettingsBlock.vue';
import { confirmAction } from '../../../confirm';
import { scopeOf } from '../../../utils';

// Also the group page (/groups/<path>/-/settings/ci_cd).
export default {
  name: 'ProjectSettingsCiCd',
  components: { GlAlert, GlBadge, GlButton, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormSelect, GlFormTextarea, GlLoadingIcon, GlModal, GlTable, ProjectRunners, SettingsBlock },
  props: { project: { type: Object, default: null }, group: { type: Object, default: null } },
  data: () => ({
    variables: [], loading: true, error: '', revealed: {}, showForm: false, editing: null, form: {}, saving: false, formError: '',
    types: [{ value: 'env_var', text: 'Variable' }, { value: 'file', text: 'File' }],
    fields: [
      { key: 'key', label: 'Key' },
      { key: 'value', label: 'Value' },
      { key: 'type', label: 'Type' },
      { key: 'flags', label: 'Attributes' },
      { key: 'actions', label: '', tdClass: 'gl-text-right gl-whitespace-nowrap' },
    ],
  }),
  computed: {
    scope() {
      return scopeOf(this);
    },
  },
  created() {
    this.load();
  },
  methods: {
    async load() {
      this.loading = true;
      try {
        this.variables = await api.all(this.scope.api('/variables'));
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    openForm(v) {
      this.editing = v;
      this.form = v
        ? { key: v.key, value: v.value, variable_type: v.variable_type || 'env_var', protected: Boolean(v.protected), masked: Boolean(v.masked) }
        : { key: '', value: '', variable_type: 'env_var', protected: false, masked: false };
      this.formError = '';
      this.showForm = true;
    },
    async save() {
      this.saving = true;
      this.formError = '';
      try {
        if (this.editing) {
          const { key, ...body } = this.form;
          await api.put(this.scope.api(`/variables/${encodeURIComponent(key)}`), body);
        } else {
          await api.post(this.scope.api('/variables'), { ...this.form, key: this.form.key.trim() });
        }
        this.showForm = false;
        await this.load();
      } catch (e) {
        this.formError = e.message;
      } finally {
        this.saving = false;
      }
    },
    async remove(v) {
      if (!(await confirmAction({ title: 'Delete variable', body: `Delete variable ${v.key}?`, ok: 'Delete variable' }))) return;
      try {
        await api.del(this.scope.api(`/variables/${encodeURIComponent(v.key)}`));
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
