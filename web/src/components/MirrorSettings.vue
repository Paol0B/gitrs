<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="info" variant="info" class="gl-mb-4" @dismiss="info = ''">{{ info }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <gl-table v-else :items="rows" :fields="fields" show-empty empty-text="No mirrors." stacked="md">
      <template #cell(url)="{ item }"><code class="gl-wrap-anywhere">{{ item.url }}</code></template>
      <template #cell(direction)="{ item }">{{ item.direction === 'push' ? 'Push' : 'Pull' }}</template>
      <template #cell(last_update_at)="{ item }">
        <time-ago v-if="item.last_update_at" :date="item.last_update_at" />
        <span v-else class="gl-text-subtle">Never</span>
      </template>
      <template #cell(last_successful_update_at)="{ item }">
        <time-ago v-if="item.last_successful_update_at" :date="item.last_successful_update_at" />
        <span v-else class="gl-text-subtle">Never</span>
      </template>
      <template #cell(status)="{ item }">
        <gl-badge :variant="status(item).variant">{{ status(item).text }}</gl-badge>
        <div v-if="item.last_error" class="gl-mt-1 gl-text-sm gl-text-danger gl-wrap-anywhere">{{ item.last_error }}</div>
      </template>
      <template #cell(actions)="{ item }">
        <div class="gl-flex gl-justify-end gl-gap-2">
          <gl-button size="small" icon="retry" :loading="busy === item.key" @click="sync(item)">Update now</gl-button>
          <gl-button size="small" variant="danger" category="secondary" icon="remove" :aria-label="`Delete mirror ${item.url}`" title="Delete" @click="remove(item)" />
        </div>
      </template>
    </gl-table>
    <gl-button v-if="!showForm" class="gl-mt-4" icon="plus" @click="showForm = true">Add a mirror</gl-button>
    <gl-form v-else class="settings-add" @submit.prevent="add">
      <gl-form-group label="Git repository URL" label-for="mirror-url" description="HTTPS only, for example https://gitlab.example.com/group/project.git">
        <gl-form-input id="mirror-url" v-model="form.url" type="url" placeholder="https://" autocomplete="off" required />
      </gl-form-group>
      <gl-form-group label="Mirror direction" label-for="mirror-direction">
        <gl-form-select id="mirror-direction" v-model="form.direction" :options="directions" width="sm" />
      </gl-form-group>
      <div class="gl-flex gl-flex-wrap gl-gap-5">
        <gl-form-group label="Username (optional)" label-for="mirror-user">
          <gl-form-input id="mirror-user" v-model="form.username" autocomplete="off" />
        </gl-form-group>
        <gl-form-group label="Password or access token (optional)" label-for="mirror-password">
          <gl-form-input id="mirror-password" v-model="form.password" type="password" autocomplete="new-password" />
        </gl-form-group>
      </div>
      <gl-form-group v-if="form.direction === 'push'" label="Options">
        <gl-form-checkbox v-model="form.keep_divergent_refs">Keep divergent refs</gl-form-checkbox>
        <gl-form-checkbox v-model="form.only_protected_branches">Mirror only protected branches</gl-form-checkbox>
      </gl-form-group>
      <gl-form-group v-else label="Options" description="A project has one pull mirror: saving replaces the current one.">
        <gl-form-checkbox v-model="form.mirror_trigger_builds">Trigger pipelines for mirror updates</gl-form-checkbox>
        <gl-form-checkbox v-model="form.only_mirror_protected_branches">Mirror only protected branches</gl-form-checkbox>
      </gl-form-group>
      <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!form.url.trim()">Mirror repository</gl-button>
      <gl-button class="gl-ml-2" @click="showForm = false">Cancel</gl-button>
    </gl-form>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormSelect, GlLoadingIcon, GlTable } from '@gitlab/ui';
import { api } from '../api';
import { mirrorUrl } from '../code';
import { confirmAction } from '../confirm';
import { projectApi } from '../utils';
import TimeAgo from './TimeAgo.vue';

const STATUS = {
  started: ['info', 'Updating'],
  finished: ['success', 'Success'],
  failed: ['danger', 'Failed'],
};
const emptyForm = () => ({
  url: '', direction: 'push', username: '', password: '',
  keep_divergent_refs: false, only_protected_branches: false, mirror_trigger_builds: false, only_mirror_protected_branches: false,
});

// Settings → Repository → Mirroring repositories: push mirrors and the project's pull mirror.
export default {
  name: 'MirrorSettings',
  components: { GlAlert, GlBadge, GlButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormSelect, GlLoadingIcon, GlTable, TimeAgo },
  props: { project: { type: Object, required: true } },
  data: () => ({
    push: [], pull: null, loading: true, saving: false, busy: '', error: '', info: '', form: emptyForm(), showForm: false,
    directions: [{ value: 'push', text: 'Push' }, { value: 'pull', text: 'Pull' }],
    fields: [
      { key: 'url', label: 'Mirrored repository' },
      { key: 'direction', label: 'Direction' },
      { key: 'last_update_at', label: 'Last update attempt' },
      { key: 'last_successful_update_at', label: 'Last successful update' },
      { key: 'status', label: 'Status' },
      { key: 'actions', label: '', tdClass: 'gl-text-right' },
    ],
  }),
  computed: {
    rows() {
      const rows = this.push.map((m) => ({ ...m, direction: 'push', key: `push:${m.id}` }));
      if (this.pull && this.pull.enabled) rows.push({ ...this.pull, direction: 'pull', key: 'pull' });
      return rows;
    },
  },
  created() {
    this.load();
  },
  methods: {
    status(m) {
      const [variant, text] = STATUS[m.update_status] || ['neutral', 'Not updated yet'];
      return { variant, text };
    },
    async load() {
      try {
        [this.push, this.pull] = await Promise.all([
          api.all(projectApi(this.project, '/remote_mirrors')),
          api.get(projectApi(this.project, '/mirror/pull')),
        ]);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async add() {
      this.saving = true;
      this.error = '';
      const f = this.form;
      const url = mirrorUrl(f.url, f.username, f.password);
      try {
        if (f.direction === 'push') {
          await api.post(projectApi(this.project, '/remote_mirrors'), {
            url, enabled: true, keep_divergent_refs: f.keep_divergent_refs, only_protected_branches: f.only_protected_branches,
          });
        } else {
          await api.put(projectApi(this.project, '/mirror/pull'), {
            url, enabled: true, mirror_trigger_builds: f.mirror_trigger_builds, only_mirror_protected_branches: f.only_mirror_protected_branches,
          });
        }
        this.form = emptyForm();
        this.showForm = false;
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
    async sync(m) {
      this.busy = m.key;
      try {
        await api.post(projectApi(this.project, m.direction === 'push' ? `/remote_mirrors/${m.id}/sync` : '/mirror/pull'));
        this.info = 'Update queued: the status changes when it runs.';
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.busy = '';
      }
    },
    async remove(m) {
      if (!(await confirmAction({ title: 'Delete mirror', body: `Stop mirroring ${m.url}?`, ok: 'Delete mirror' }))) return;
      try {
        // An empty url removes the pull mirror and its credentials.
        if (m.direction === 'push') await api.del(projectApi(this.project, `/remote_mirrors/${m.id}`));
        else await api.put(projectApi(this.project, '/mirror/pull'), { url: '', enabled: false });
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
