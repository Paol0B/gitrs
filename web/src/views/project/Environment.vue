<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="!env && !error" size="md" class="gl-my-5" />
    <template v-if="env">
      <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-pb-3">
        <h1 class="gl-m-0 gl-break-all gl-text-size-h1">{{ env.name }}</h1>
        <gl-badge :variant="STATES[env.state] || 'neutral'">{{ env.state }}</gl-badge>
        <gl-badge variant="neutral">{{ env.tier }}</gl-badge>
        <div class="gl-grow"></div>
        <gl-button v-if="externalUrl" icon="external-link" :href="externalUrl" target="_blank" rel="noopener noreferrer">Open</gl-button>
        <gl-button v-if="level >= 30" icon="pencil" @click="openEdit">Edit</gl-button>
        <gl-button v-if="level >= 30 && env.state === 'available'" icon="stop" variant="danger" category="secondary" @click="stop">Stop</gl-button>
        <gl-button v-if="level >= 40 && env.state === 'stopped'" variant="danger" category="secondary" @click="remove">Delete</gl-button>
      </div>
      <p v-if="env.external_url" class="gl-break-all gl-text-subtle">External URL: {{ env.external_url }}</p>
      <p v-if="env.auto_stop_at && env.state === 'available'" class="gl-flex gl-items-center gl-gap-1 gl-text-subtle">
        <gl-icon name="timer" />Auto stop <time-ago :date="env.auto_stop_at" />
      </p>

      <h2 class="gl-heading-3">Deployments</h2>
      <gl-loading-icon v-if="loadingDeployments" size="md" class="gl-my-5" />
      <gl-table v-else :items="deployments" :fields="fields" show-empty empty-text="No deployments yet." stacked="md">
        <template #cell(iid)="{ item }"><span class="gl-font-bold">#{{ item.iid }}</span></template>
        <template #cell(status)="{ item }"><status-badge :status="item.status" /></template>
        <template #cell(commit)="{ item }">
          <div class="gl-flex gl-flex-col">
            <router-link :to="refUrl(project, 'tree', item.ref)" class="gl-font-monospace">{{ item.ref }}</router-link>
            <router-link :to="url(`/-/commit/${item.sha}`)" class="gl-font-monospace gl-text-sm gl-text-subtle">{{ item.sha.slice(0, 8) }}</router-link>
          </div>
        </template>
        <template #cell(job)="{ item }">
          <router-link v-if="item.deployable" :to="url(`/-/jobs/${item.deployable.id}`)">{{ item.deployable.name }} #{{ item.deployable.id }}</router-link>
        </template>
        <template #cell(user)="{ item }"><user-link v-if="item.user" :user="item.user" :show-name="false" /></template>
        <template #cell(created)="{ item }"><time-ago :date="item.created_at" /></template>
        <template #cell(actions)="{ item }">
          <gl-button v-if="level >= 30 && item.deployable && RETRYABLE.includes(item.deployable.status)" size="small" icon="retry" @click="redeploy(item)">Re-deploy</gl-button>
        </template>
      </gl-table>
      <pager :info="pageInfo" />

      <gl-modal v-model="showEdit" modal-id="env-edit" title="Edit environment" :action-primary="{ text: 'Save changes', attributes: { variant: 'confirm', loading: saving } }" :action-cancel="{ text: 'Cancel' }" @primary.prevent="save">
        <gl-form-group label="External URL" label-for="env-edit-url" description="Leave empty to remove it.">
          <gl-form-input id="env-edit-url" v-model="editUrl" type="url" placeholder="https://staging.example.com" />
        </gl-form-group>
        <p v-if="formError" class="gl-mb-0 gl-text-danger">{{ formError }}</p>
      </gl-modal>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlIcon, GlLoadingIcon, GlModal, GlTable } from '@gitlab/ui';
import { api } from '../../api';
import { safeHttpUrl } from '../../ci';
import { confirmAction } from '../../confirm';
import Pager from '../../components/Pager.vue';
import StatusBadge from '../../components/StatusBadge.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { accessLevel, projectApi, projectUrl, refUrl } from '../../utils';

const STATES = { available: 'success', stopping: 'warning', stopped: 'neutral' };
// Jobs the API retries (POST /jobs/:id/retry).
const RETRYABLE = ['success', 'failed', 'canceled'];

// One environment: actions and its deployments, newest first. Re-deploy retries the deployment's job.
export default {
  name: 'ProjectEnvironment',
  components: { GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlIcon, GlLoadingIcon, GlModal, GlTable, Pager, StatusBadge, TimeAgo, UserLink },
  props: { project: { type: Object, required: true } },
  data: () => ({
    STATES, RETRYABLE, env: null, deployments: [], pageInfo: null, loadingDeployments: true, error: '',
    showEdit: false, editUrl: '', saving: false, formError: '',
    fields: [
      { key: 'iid', label: 'ID' },
      { key: 'status', label: 'Status' },
      { key: 'commit', label: 'Ref / commit' },
      { key: 'job', label: 'Job' },
      { key: 'user', label: 'Triggerer' },
      { key: 'created', label: 'Created' },
      { key: 'actions', label: '', tdClass: 'gl-text-right gl-whitespace-nowrap' },
    ],
  }),
  computed: {
    level() {
      return accessLevel(this.project);
    },
    base() {
      return projectApi(this.project, `/environments/${this.$route.params.eid}`);
    },
    externalUrl() {
      return safeHttpUrl(this.env.external_url);
    },
  },
  watch: {
    '$route.params.eid': {
      immediate: true,
      handler() {
        this.env = null;
        this.load();
      },
    },
    '$route.query.page': 'loadDeployments',
  },
  methods: {
    refUrl,
    url(s) {
      return projectUrl(this.project, s);
    },
    async load() {
      try {
        this.env = await api.get(this.base);
        document.title = `${this.env.name} · Environments · ${this.project.name}`;
        await this.loadDeployments();
      } catch (e) {
        this.error = e.status === 404 ? 'Environment not found.' : e.message;
      }
    },
    async loadDeployments() {
      if (!this.env) return;
      try {
        const q = { environment: this.env.name, order_by: 'id', sort: 'desc', page: this.$route.query.page || 1, per_page: 20 };
        const r = await api.page(projectApi(this.project, '/deployments'), q);
        this.deployments = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loadingDeployments = false;
      }
    },
    async act(fn) {
      this.error = '';
      try {
        await fn();
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    async stop() {
      if (!(await confirmAction({ title: 'Stop environment', body: `Stop ${this.env.name}? Its stop job runs if it has one.`, ok: 'Stop environment' }))) return;
      await this.act(() => api.post(`${this.base}/stop`));
    },
    async redeploy(d) {
      const body = `Run job ${d.deployable.name} again to deploy ${d.sha.slice(0, 8)} to ${this.env.name}?`;
      if (!(await confirmAction({ title: 'Re-deploy environment', body, ok: 'Re-deploy', danger: false }))) return;
      await this.act(() => api.post(projectApi(this.project, `/jobs/${d.deployable.id}/retry`)));
    },
    async remove() {
      if (!(await confirmAction({ title: 'Delete environment', body: `Delete ${this.env.name} and its deployment history? This cannot be undone.`, ok: 'Delete environment' }))) return;
      try {
        await api.del(this.base);
        this.$router.push(this.url('/-/environments?scope=stopped')).catch(() => {});
      } catch (e) {
        this.error = e.message;
      }
    },
    openEdit() {
      this.editUrl = this.env.external_url || '';
      this.formError = '';
      this.showEdit = true;
    },
    async save() {
      this.saving = true;
      this.formError = '';
      try {
        this.env = { ...this.env, ...(await api.put(this.base, { external_url: this.editUrl.trim() })) };
        this.showEdit = false;
      } catch (e) {
        this.formError = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
