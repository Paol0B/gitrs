<template>
  <div>
    <h1 class="gl-mb-5 gl-mt-0 gl-text-size-h1">Repository settings</h1>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <settings-block title="Protected branches" expanded>
      <template #description>
        Protected branches limit who can push and merge, and forbid force pushes unless allowed. Wildcards like <code>release/*</code> are supported.
      </template>
      <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
      <gl-table v-else :items="protectedBranches" :fields="fields" show-empty empty-text="No protected branches." stacked="md">
        <template #cell(name)="{ item }"><code>{{ item.name }}</code></template>
        <template #cell(merge)="{ item }">{{ describe(item.merge_access_levels) }}</template>
        <template #cell(push)="{ item }">{{ describe(item.push_access_levels) }}</template>
        <template #cell(force)="{ item }">
          <gl-toggle :value="item.allow_force_push" :is-loading="busy === `${item.id}:allow_force_push`" :label="`Allow force push to ${item.name}`" label-position="hidden" @change="patch(item, 'allow_force_push', $event)" />
        </template>
        <template #cell(owners)="{ item }">
          <gl-toggle
            :value="item.code_owner_approval_required"
            :is-loading="busy === `${item.id}:code_owner_approval_required`"
            :label="`Require code owner approval on ${item.name}`"
            label-position="hidden"
            @change="patch(item, 'code_owner_approval_required', $event)"
          />
        </template>
        <template #cell(actions)="{ item }">
          <gl-button size="small" variant="danger" category="secondary" @click="unprotect(item)">Unprotect</gl-button>
        </template>
      </gl-table>
      <gl-button v-if="!showForm" class="gl-mt-4" icon="plus" @click="showForm = true">Protect a branch</gl-button>
      <div v-else class="settings-add gl-flex gl-flex-wrap gl-items-end gl-gap-3">
        <gl-form-group label="Branch or wildcard" label-for="pb-name" class="gl-mb-0">
          <gl-form-input id="pb-name" v-model="form.name" list="pb-branches" placeholder="main" autocomplete="off" />
          <datalist id="pb-branches"><option v-for="b in branches" :key="b" :value="b"></option></datalist>
        </gl-form-group>
        <gl-form-group label="Allowed to merge" label-for="pb-merge" class="gl-mb-0">
          <gl-form-select id="pb-merge" v-model="form.merge_access_level" :options="levels" />
        </gl-form-group>
        <gl-form-group label="Allowed to push" label-for="pb-push" class="gl-mb-0">
          <gl-form-select id="pb-push" v-model="form.push_access_level" :options="levels" />
        </gl-form-group>
        <gl-form-checkbox v-model="form.allow_force_push" class="gl-mb-2">Allow force push</gl-form-checkbox>
        <gl-form-checkbox v-model="form.code_owner_approval_required" class="gl-mb-2">Require approval from code owners</gl-form-checkbox>
        <gl-button variant="confirm" :disabled="!form.name.trim()" :loading="saving" @click="protect">Protect</gl-button>
        <gl-button @click="showForm = false">Cancel</gl-button>
      </div>
    </settings-block>

    <settings-block
      title="Mirroring repositories"
      description="Push mirrors receive this repository's branches and tags after each push (at most every 5 minutes); a pull mirror updates this repository from another one. Credentials are stored encrypted and never shown again."
    >
      <mirror-settings :project="project" />
    </settings-block>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormSelect, GlLoadingIcon, GlTable, GlToggle } from '@gitlab/ui';
import { api } from '../../../api';
import MirrorSettings from '../../../components/MirrorSettings.vue';
import SettingsBlock from '../../../components/SettingsBlock.vue';
import { confirmAction } from '../../../confirm';
import { refNames } from '../../../refs';
import { ACCESS_NAMES, projectApi } from '../../../utils';

export default {
  name: 'ProjectSettingsRepository',
  components: { GlAlert, GlButton, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormSelect, GlLoadingIcon, GlTable, GlToggle, MirrorSettings, SettingsBlock },
  props: { project: { type: Object, required: true } },
  data: () => ({
    protectedBranches: [], branches: [], loading: true, saving: false, error: '', busy: '', showForm: false,
    form: { name: '', merge_access_level: 40, push_access_level: 40, allow_force_push: false, code_owner_approval_required: false },
    levels: [
      { value: 40, text: 'Maintainers' },
      { value: 30, text: 'Developers + Maintainers' },
      { value: 0, text: 'No one' },
    ],
    fields: [
      { key: 'name', label: 'Branch' },
      { key: 'merge', label: 'Allowed to merge' },
      { key: 'push', label: 'Allowed to push' },
      { key: 'force', label: 'Allowed to force push' },
      { key: 'owners', label: 'Code owner approval' },
      { key: 'actions', label: '', tdClass: 'gl-text-right' },
    ],
  }),
  created() {
    this.load();
    refNames(this.project).then((r) => { this.branches = r.branches; }).catch(() => {});
  },
  methods: {
    describe(levels) {
      return (levels || []).map((l) => l.access_level_description || ACCESS_NAMES[l.access_level]).join(', ') || '—';
    },
    async load() {
      this.loading = true;
      try {
        this.protectedBranches = await api.all(projectApi(this.project, '/protected_branches'));
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async protect() {
      this.saving = true;
      try {
        await api.post(projectApi(this.project, '/protected_branches'), { ...this.form, name: this.form.name.trim() });
        this.form.name = '';
        this.showForm = false;
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
    async patch(pb, field, value) {
      this.busy = `${pb.id}:${field}`;
      try {
        const updated = await api.patch(projectApi(this.project, `/protected_branches/${encodeURIComponent(pb.name)}`), { [field]: value });
        this.protectedBranches = this.protectedBranches.map((b) => (b.id === pb.id ? updated : b));
      } catch (e) {
        this.error = e.message;
      } finally {
        this.busy = '';
      }
    },
    async unprotect(pb) {
      if (!(await confirmAction({ title: 'Unprotect branch', body: `Remove protection from "${pb.name}"? Developers will be able to push and force push to it.`, ok: 'Unprotect' }))) return;
      try {
        await api.del(projectApi(this.project, `/protected_branches/${encodeURIComponent(pb.name)}`));
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
