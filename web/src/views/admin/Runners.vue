<template>
  <div class="page">
    <page-header title="Runners" description="Instance runners run jobs of every project. Jobs are matched to runners by tags.">
      <template #actions>
        <gl-button variant="confirm" @click="openForm(null)">New instance runner</gl-button>
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <runner-token v-if="registered" :token="registered" @dismiss="registered = ''" />
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <gl-table v-else :items="runners" :fields="fields" show-empty empty-text="No runners yet." stacked="md">
      <template #cell(status)="{ item }">
        <gl-badge :variant="item.status === 'online' ? 'success' : item.status === 'offline' ? 'danger' : 'neutral'">{{ (item.status || '').replace(/_/g, ' ') }}</gl-badge>
        <gl-badge v-if="item.paused" variant="warning" class="gl-ml-1">paused</gl-badge>
      </template>
      <template #cell(runner)="{ item }">
        <div class="gl-font-bold">#{{ item.id }} {{ item.description }}</div>
        <div v-if="item.ip_address" class="gl-text-sm gl-text-subtle">{{ item.ip_address }}</div>
      </template>
      <template #cell(created_at)="{ item }"><time-ago :date="item.created_at" /></template>
      <template #cell(actions)="{ item }">
        <gl-button size="small" icon="pencil" :aria-label="`Edit runner ${item.id}`" title="Edit" @click="openForm(item)" />
        <gl-button size="small" icon="remove" variant="danger" category="secondary" :aria-label="`Delete runner ${item.id}`" title="Delete" @click="remove(item)" />
      </template>
    </gl-table>
    <pager :info="pageInfo" />

    <gl-modal v-model="showForm" modal-id="runner-form" :title="editing ? `Edit runner #${editing.id}` : 'New instance runner'" :action-primary="{ text: editing ? 'Save changes' : 'Create runner', attributes: { variant: 'confirm', loading: saving } }" :action-cancel="{ text: 'Cancel' }" @primary.prevent="save">
      <gl-loading-icon v-if="formLoading" size="md" />
      <template v-else>
        <gl-form-group label="Runner description" label-for="r-desc">
          <gl-form-input id="r-desc" v-model="form.description" />
        </gl-form-group>
        <gl-form-group label="Tags" label-for="r-tags" description="Comma-separated, e.g. docker, linux">
          <gl-form-input id="r-tags" v-model="form.tags" />
        </gl-form-group>
        <gl-form-checkbox v-model="form.run_untagged">Run untagged jobs</gl-form-checkbox>
        <gl-form-checkbox v-model="form.paused">Paused (does not pick new jobs)</gl-form-checkbox>
        <gl-form-group label="Maximum job timeout (seconds, optional)" label-for="r-timeout" description="At least 600 seconds. Overrides longer project or job timeouts." class="gl-mt-4">
          <gl-form-input id="r-timeout" v-model="form.maximum_timeout" type="number" min="600" class="gl-w-20" />
        </gl-form-group>
      </template>
      <p v-if="formError" class="gl-mt-3 gl-text-danger">{{ formError }}</p>
    </gl-modal>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlFormCheckbox, GlFormGroup, GlFormInput, GlLoadingIcon, GlModal, GlTable } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import { confirmAction } from '../../confirm';
import Pager from '../../components/Pager.vue';
import RunnerToken from '../../components/RunnerToken.vue';
import TimeAgo from '../../components/TimeAgo.vue';

export default {
  name: 'AdminRunners',
  components: { PageHeader, GlAlert, GlBadge, GlButton, GlFormCheckbox, GlFormGroup, GlFormInput, GlLoadingIcon, GlModal, GlTable, Pager, RunnerToken, TimeAgo },
  data: () => ({
    runners: [], pageInfo: null, loading: true, error: '', registered: '',
    showForm: false, editing: null, form: {}, formLoading: false, saving: false, formError: '',
    fields: [
      { key: 'status', label: 'Status' },
      { key: 'runner', label: 'Runner' },
      { key: 'created_at', label: 'Created' },
      { key: 'actions', label: '', tdClass: 'gl-text-right gl-whitespace-nowrap' },
    ],
  }),
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  methods: {
    async load() {
      document.title = 'Runners · Admin · gitrs';
      this.loading = true;
      try {
        const r = await api.page('/runners/all', { page: this.$route.query.page || 1, per_page: 20 });
        this.runners = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async openForm(runner) {
      this.editing = runner;
      this.formError = '';
      this.form = { description: '', tags: '', run_untagged: true, paused: false, maximum_timeout: '' };
      this.showForm = true;
      if (!runner) return;
      this.formLoading = true;
      try {
        const d = await api.get(`/runners/${runner.id}`);
        const tags = Array.isArray(d.tag_list) ? d.tag_list.join(', ') : d.tag_list || '';
        this.form = { description: d.description || '', tags, run_untagged: Boolean(d.run_untagged), paused: Boolean(d.paused), maximum_timeout: d.maximum_timeout || '' };
      } catch (e) {
        this.formError = e.message;
      } finally {
        this.formLoading = false;
      }
    },
    async save() {
      this.saving = true;
      this.formError = '';
      const tags = this.form.tags.split(',').map((t) => t.trim()).filter(Boolean);
      const body = { description: this.form.description, run_untagged: this.form.run_untagged, paused: this.form.paused };
      if (this.form.maximum_timeout !== '' && this.form.maximum_timeout !== null) body.maximum_timeout = Number(this.form.maximum_timeout);
      try {
        if (this.editing) {
          await api.put(`/runners/${this.editing.id}`, { ...body, tag_list: tags });
        } else {
          const r = await api.post('/user/runners', { ...body, runner_type: 'instance_type', tag_list: tags.join(','), locked: false });
          this.registered = r.token;
        }
        this.showForm = false;
        await this.load();
      } catch (e) {
        this.formError = e.message;
      } finally {
        this.saving = false;
      }
    },
    async remove(runner) {
      if (!(await confirmAction({ title: 'Delete runner', body: `Delete runner #${runner.id}? It stops picking jobs immediately.`, ok: 'Delete runner' }))) return;
      try {
        await api.del(`/runners/${runner.id}`);
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
