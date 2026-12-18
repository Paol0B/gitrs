<template>
  <settings-block title="Runners">
    <template #description>
      <template v-if="group">Runners run the jobs of the projects in this group and its subgroups. Group runners serve every project below the group that registered them; instance runners serve every project and are managed by an administrator.</template>
      <template v-else>Runners run this project's jobs. Project runners serve only the projects they are enabled for; instance runners serve every project and are managed by an administrator.</template>
    </template>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <runner-token v-if="token" :token="token" :title="tokenTitle" @dismiss="token = ''" />
    <div class="settings-row">
      <h3>{{ kindName }} runners</h3>
      <p class="gl-text-subtle">
        A runner takes jobs as long as whoever registered it is {{ group ? 'an Owner of its group' : 'a Maintainer of the project' }}. To keep the runner of someone who left, reset its token and register it again.
      </p>
      <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
      <gl-table v-else :items="ownRunners" :fields="canCreate ? fields : fields.slice(0, 2)" show-empty :empty-text="`No ${kindName.toLowerCase()} runners yet.`" stacked="md">
        <template #cell(runner)="{ item }">
          <span class="gl-inline-flex gl-items-center gl-gap-2">
            <gl-icon name="status-active" :size="12" :variant="dot(item)" />
            <span class="gl-font-bold">#{{ item.id }}</span> {{ item.description }}
          </span>
        </template>
        <template #cell(status)="{ item }">{{ statusText(item) }}</template>
        <template #cell(actions)="{ item }">
          <gl-button size="small" @click="pause(item)">{{ item.paused ? 'Resume' : 'Pause' }}</gl-button>
          <gl-button size="small" @click="resetToken(item)">Reset token</gl-button>
          <gl-button v-if="project" size="small" variant="danger" category="secondary" @click="disable(item)">Remove from project</gl-button>
          <gl-button size="small" variant="danger" category="secondary" @click="remove(item)">Delete</gl-button>
        </template>
      </gl-table>
      <gl-button v-if="canCreate" class="gl-mt-4" icon="plus" @click="openForm">New {{ kindName.toLowerCase() }} runner</gl-button>
    </div>
    <template v-if="!loading">
      <div v-if="project && groupRunners.length" class="settings-row">
        <h3>Group runners</h3>
        <p class="gl-text-subtle">Registered on the groups above this project; managed in their CI/CD settings.</p>
        <gl-table :items="groupRunners" :fields="fields.slice(0, 2)" stacked="md">
          <template #cell(runner)="{ item }">
            <span class="gl-inline-flex gl-items-center gl-gap-2">
              <gl-icon name="status-active" :size="12" :variant="dot(item)" />
              <span class="gl-font-bold">#{{ item.id }}</span> {{ item.description }}
            </span>
          </template>
          <template #cell(status)="{ item }">{{ statusText(item) }}</template>
        </gl-table>
      </div>
      <div class="settings-row">
        <h3>Instance runners</h3>
        <gl-toggle v-if="project" :value="project.shared_runners_enabled" :is-loading="toggling" label="Enable instance runners for this project" @change="toggleShared" />
        <gl-table v-if="group || project.shared_runners_enabled" :items="instanceRunners" :fields="fields.slice(0, 2)" show-empty empty-text="No instance runners." stacked="md" class="gl-mt-3">
          <template #cell(runner)="{ item }">
            <span class="gl-inline-flex gl-items-center gl-gap-2">
              <gl-icon name="status-active" :size="12" :variant="dot(item)" />
              <span class="gl-font-bold">#{{ item.id }}</span> {{ item.description }}
            </span>
          </template>
          <template #cell(status)="{ item }">{{ statusText(item) }}</template>
        </gl-table>
      </div>
    </template>

    <gl-modal v-model="showForm" modal-id="project-runner-form" :title="`New ${kindName.toLowerCase()} runner`" :action-primary="{ text: 'Create runner', attributes: { variant: 'confirm', loading: saving } }" :action-cancel="{ text: 'Cancel' }" @primary.prevent="create">
      <gl-form-group label="Runner description" label-for="pr-desc">
        <gl-form-input id="pr-desc" v-model="form.description" />
      </gl-form-group>
      <gl-form-group label="Tags" label-for="pr-tags" description="Comma-separated, e.g. docker, linux">
        <gl-form-input id="pr-tags" v-model="form.tags" />
      </gl-form-group>
      <gl-form-checkbox v-model="form.run_untagged">Run untagged jobs</gl-form-checkbox>
      <p v-if="formError" class="gl-mt-3 gl-text-danger">{{ formError }}</p>
    </gl-modal>
  </settings-block>
</template>

<script>
import { GlAlert, GlButton, GlFormCheckbox, GlFormGroup, GlFormInput, GlIcon, GlLoadingIcon, GlModal, GlTable, GlToggle } from '@gitlab/ui';
import { api } from '../api';
import { confirmAction } from '../confirm';
import { ACCESS, groupApi, groupLevel, projectApi } from '../utils';
import RunnerToken from './RunnerToken.vue';
import SettingsBlock from './SettingsBlock.vue';

// Runners section of Settings > CI/CD (Maintainer): project runners and the instance runners
// toggle. Emits "project-updated" with the PUT /projects/:id response. With `group`: the group
// runners of the group and the groups above, and the instance runners; Owners create group runners.
export default {
  name: 'ProjectRunners',
  components: { GlAlert, GlButton, GlFormCheckbox, GlFormGroup, GlFormInput, GlIcon, GlLoadingIcon, GlModal, GlTable, GlToggle, RunnerToken, SettingsBlock },
  props: { project: { type: Object, default: null }, group: { type: Object, default: null } },
  data: () => ({
    runners: [], loading: true, error: '', token: '', tokenTitle: undefined, toggling: false, showForm: false, form: {}, saving: false, formError: '',
    fields: [
      { key: 'runner', label: 'Runner' },
      { key: 'status', label: 'Status' },
      { key: 'actions', label: '', tdClass: 'gl-text-right gl-whitespace-nowrap' },
    ],
  }),
  computed: {
    kindName() {
      return this.group ? 'Group' : 'Project';
    },
    canCreate() {
      return !this.group || groupLevel(this.group) >= ACCESS.OWNER;
    },
    ownRunners() {
      return this.runners.filter((r) => r.runner_type === (this.group ? 'group_type' : 'project_type'));
    },
    groupRunners() {
      return this.runners.filter((r) => r.runner_type === 'group_type');
    },
    instanceRunners() {
      return this.runners.filter((r) => r.runner_type === 'instance_type');
    },
  },
  created() {
    this.load();
  },
  methods: {
    dot(r) {
      return { online: 'success', offline: 'danger' }[r.status] || 'subtle';
    },
    statusText(r) {
      return (r.status || '').replace(/_/g, ' ');
    },
    async load() {
      try {
        this.runners = await api.get(this.group ? groupApi(this.group, '/runners') : projectApi(this.project, '/runners'));
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    openForm() {
      this.form = { description: '', tags: '', run_untagged: true };
      this.formError = '';
      this.showForm = true;
    },
    async create() {
      this.saving = true;
      this.formError = '';
      const tags = this.form.tags.split(',').map((t) => t.trim()).filter(Boolean);
      try {
        const target = this.group ? { runner_type: 'group_type', group_id: this.group.id } : { runner_type: 'project_type', project_id: this.project.id };
        const r = await api.post('/user/runners', {
          ...target, description: this.form.description, tag_list: tags.join(','),
          run_untagged: this.form.run_untagged, locked: false, paused: false,
        });
        this.tokenTitle = undefined;
        this.token = r.token;
        this.showForm = false;
        await this.load();
      } catch (e) {
        this.formError = e.message;
      } finally {
        this.saving = false;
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
    pause(r) {
      return this.act(() => api.put(`/runners/${r.id}`, { paused: !r.paused }));
    },
    async resetToken(r) {
      const body = `Reset the token of runner #${r.id}? Machines registered with the current token stop taking jobs until you register them again with the new one.`;
      if (!(await confirmAction({ title: 'Reset token', body, ok: 'Reset token' }))) return;
      await this.act(async () => {
        const { token } = await api.post(`/runners/${r.id}/reset_authentication_token`);
        this.tokenTitle = `New token of runner #${r.id}`;
        this.token = token;
      });
    },
    async remove(r) {
      const body = `Delete runner #${r.id}? It stops taking jobs at once.`;
      if (!(await confirmAction({ title: 'Delete runner', body, ok: 'Delete runner' }))) return;
      await this.act(() => api.del(`/runners/${r.id}`));
    },
    async disable(r) {
      const body = `Remove runner #${r.id} from this project? It stops taking this project's jobs. When no project uses it any more, only an administrator can delete it.`;
      if (!(await confirmAction({ title: 'Remove runner', body, ok: 'Remove runner' }))) return;
      await this.act(() => api.del(projectApi(this.project, `/runners/${r.id}`)));
    },
    async toggleShared(on) {
      this.toggling = true;
      try {
        this.$emit('project-updated', await api.put(projectApi(this.project), { shared_runners_enabled: on }));
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.toggling = false;
      }
    },
  },
};
</script>
