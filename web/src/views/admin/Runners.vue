<template>
  <div class="page">
    <page-header title="Runners" description="Instance runners run jobs of every project. Jobs are matched to runners by tags.">
      <template #actions>
        <gl-button variant="confirm" @click="openForm(null)">New instance runner</gl-button>
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="registered" variant="success" title="Runner created" class="gl-mb-4" @dismiss="registered = null">
      <p>Register it on the machine where gitlab-runner is installed. The token is shown only now.</p>
      <gl-form-input-group :value="registered.command" readonly select-on-click class="gl-font-monospace">
        <template #append><gl-clipboard-button :text="registered.command" title="Copy command" /></template>
      </gl-form-input-group>
      <p class="gl-mb-0 gl-mt-3">Token: <code class="gl-break-all">{{ registered.token }}</code> <gl-clipboard-button :text="registered.token" title="Copy token" size="small" category="tertiary" /></p>
    </gl-alert>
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
import {
  GlAlert, GlBadge, GlButton, GlClipboardButton, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormInputGroup, GlLoadingIcon, GlModal, GlTable,
} from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import { confirmAction } from '../../confirm';
import Pager from '../../components/Pager.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { session } from '../../session';

export default {
  name: 'AdminRunners',
  components: { PageHeader, GlAlert, GlBadge, GlButton, GlClipboardButton, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormInputGroup, GlLoadingIcon, GlModal, GlTable, Pager, TimeAgo },
  data: () => ({
    runners: [], pageInfo: null, loading: true, error: '', registered: null,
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
          this.registered = { token: r.token, command: `gitlab-runner register --url ${session.externalUrl} --token ${r.token}` };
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
