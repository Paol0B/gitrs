<template>
  <div>
    <page-header title="Environments" description="Environments are where code is deployed, such as staging or production. Jobs with an environment create their deployments.">
      <template v-if="level >= 30" #actions>
        <gl-button variant="confirm" @click="openNew">New environment</gl-button>
      </template>
    </page-header>
    <nav-tabs :items="tabs" />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <empty-state
      v-else-if="!items.length"
      illustration="pipeline"
      :title="stopped ? 'There are no stopped environments' : 'There are no environments yet'"
      description="Add environment: name to a job in .gitlab-ci.yml to deploy to an environment."
    />
    <div v-else class="gl-rounded-base gl-border-1 gl-border-solid gl-border-default">
      <div v-for="item in items" :key="item.key" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3 last:gl-border-b-0" :class="{ 'gl-pl-8': item.nested }">
        <template v-if="item.folder">
          <gl-button category="tertiary" :icon="open[item.folder] ? 'chevron-down' : 'chevron-right'" :aria-expanded="String(Boolean(open[item.folder]))" @click="open = { ...open, [item.folder]: !open[item.folder] }">
            <span class="gl-inline-flex gl-items-center gl-gap-2 gl-font-bold"><gl-icon name="folder" />{{ item.folder }}</span>
          </gl-button>
          <gl-badge variant="neutral">{{ item.count }}</gl-badge>
        </template>
        <template v-else>
          <div class="gl-min-w-0 gl-grow">
            <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-2">
              <router-link :to="url(`/-/environments/${item.env.id}`)" class="gl-break-all gl-font-bold">{{ item.env.name }}</router-link>
              <gl-badge v-if="item.env.state === 'stopping'" variant="warning">stopping</gl-badge>
            </div>
            <div v-if="item.env.last_deployment" class="gl-mt-1 gl-flex gl-flex-wrap gl-items-center gl-gap-2 gl-text-sm">
              <span class="gl-font-bold">#{{ item.env.last_deployment.iid }}</span>
              <status-badge :status="item.env.last_deployment.status" />
              <gl-icon name="branch" :size="12" />
              <router-link :to="refUrl(project, 'tree', item.env.last_deployment.ref)" class="gl-font-monospace">{{ item.env.last_deployment.ref }}</router-link>
              <router-link :to="url(`/-/commit/${item.env.last_deployment.sha}`)" class="gl-font-monospace">{{ item.env.last_deployment.sha.slice(0, 8) }}</router-link>
              <router-link v-if="item.env.last_deployment.deployable" :to="url(`/-/jobs/${item.env.last_deployment.deployable.id}`)">
                {{ item.env.last_deployment.deployable.name }} #{{ item.env.last_deployment.deployable.id }}
              </router-link>
              <user-link v-if="item.env.last_deployment.user" :user="item.env.last_deployment.user" :size="16" :show-name="false" />
              <time-ago :date="item.env.last_deployment.created_at" class="gl-text-subtle" />
            </div>
            <div v-else class="gl-mt-1 gl-text-sm gl-text-subtle">No deployments yet</div>
            <div v-if="item.env.auto_stop_at && item.env.state === 'available'" class="gl-mt-1 gl-flex gl-items-center gl-gap-1 gl-text-sm gl-text-subtle">
              <gl-icon name="timer" :size="12" />Auto stop <time-ago :date="item.env.auto_stop_at" />
            </div>
          </div>
          <gl-button v-if="safeHttpUrl(item.env.external_url)" icon="external-link" :href="safeHttpUrl(item.env.external_url)" target="_blank" rel="noopener noreferrer">Open</gl-button>
          <gl-button v-if="level >= 30 && item.env.state === 'available'" icon="stop" variant="danger" category="secondary" @click="stop(item.env)">Stop</gl-button>
        </template>
      </div>
    </div>

    <gl-modal v-model="showNew" modal-id="env-new" title="New environment" :action-primary="{ text: 'Create environment', attributes: { variant: 'confirm', loading: saving } }" :action-cancel="{ text: 'Cancel' }" @primary.prevent="create">
      <gl-form-group label="Name" label-for="env-name" description="Use folder/name, e.g. review/my-branch, to group environments.">
        <gl-form-input id="env-name" v-model="form.name" />
      </gl-form-group>
      <gl-form-group label="External URL (optional)" label-for="env-url">
        <gl-form-input id="env-url" v-model="form.external_url" type="url" placeholder="https://staging.example.com" />
      </gl-form-group>
      <p v-if="formError" class="gl-mb-0 gl-text-danger">{{ formError }}</p>
    </gl-modal>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlIcon, GlLoadingIcon, GlModal } from '@gitlab/ui';
import { api } from '../../api';
import { envFolders, safeHttpUrl } from '../../ci';
import { confirmAction } from '../../confirm';
import EmptyState from '../../components/EmptyState.vue';
import NavTabs from '../../components/NavTabs.vue';
import PageHeader from '../../components/PageHeader.vue';
import StatusBadge from '../../components/StatusBadge.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { accessLevel, compact, projectApi, projectUrl, refUrl } from '../../utils';

// Environments in Available / Stopped tabs, grouped in folders by the part of the name before "/".
export default {
  name: 'ProjectEnvironments',
  components: { EmptyState, GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlIcon, GlLoadingIcon, GlModal, NavTabs, PageHeader, StatusBadge, TimeAgo, UserLink },
  props: { project: { type: Object, required: true } },
  data: () => ({ envs: [], loading: true, error: '', open: {}, showNew: false, form: {}, saving: false, formError: '' }),
  computed: {
    level() {
      return accessLevel(this.project);
    },
    stopped() {
      return this.$route.query.scope === 'stopped';
    },
    // "stopping" stays under Available, as in GitLab.
    tabs() {
      const n = this.envs.filter((e) => e.state === 'stopped').length;
      return [
        { text: 'Available', to: { query: {} }, count: this.envs.length - n, active: !this.stopped },
        { text: 'Stopped', to: { query: { scope: 'stopped' } }, count: n, active: this.stopped },
      ];
    },
    items() {
      const out = [];
      envFolders(this.envs.filter((e) => (e.state === 'stopped') === this.stopped)).forEach((r) => {
        if (!r.folder) {
          out.push({ key: `e${r.env.id}`, env: r.env });
          return;
        }
        out.push({ key: `f${r.folder}`, folder: r.folder, count: r.envs.length });
        if (this.open[r.folder]) r.envs.forEach((env) => out.push({ key: `e${env.id}`, env, nested: true }));
      });
      return out;
    },
  },
  created() {
    this.load();
  },
  methods: {
    refUrl,
    safeHttpUrl,
    url(s) {
      return projectUrl(this.project, s);
    },
    async load() {
      try {
        // shortcut: the first 1000 environments, split into tabs and folders here; page on the server if projects get more.
        this.envs = await api.all(projectApi(this.project, '/environments'), {}, 1000);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async stop(env) {
      if (!(await confirmAction({ title: 'Stop environment', body: `Stop ${env.name}? Its stop job runs if it has one.`, ok: 'Stop environment' }))) return;
      try {
        await api.post(projectApi(this.project, `/environments/${env.id}/stop`));
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    openNew() {
      this.form = { name: '', external_url: '' };
      this.formError = '';
      this.showNew = true;
    },
    async create() {
      this.saving = true;
      this.formError = '';
      try {
        const env = await api.post(projectApi(this.project, '/environments'), compact({ name: this.form.name.trim(), external_url: this.form.external_url.trim() }));
        this.showNew = false;
        this.$router.push(this.url(`/-/environments/${env.id}`)).catch(() => {});
      } catch (e) {
        this.formError = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
