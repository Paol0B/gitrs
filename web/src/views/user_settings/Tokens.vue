<template>
  <div class="page">
    <h1 class="gl-mt-0 gl-text-size-h1">Access tokens</h1>
    <p class="gl-text-subtle">
      Personal access tokens authenticate Git over HTTPS (use the token as the password) and API clients such as glab.
    </p>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="created" variant="success" class="gl-mb-4" title="Your new personal access token" @dismiss="created = null">
      <p>Copy it now: you won't be able to see it again.</p>
      <gl-form-input-group :value="created.token" readonly select-on-click class="gl-max-w-48">
        <template #append><gl-clipboard-button :text="created.token" title="Copy token" /></template>
      </gl-form-input-group>
    </gl-alert>

    <settings-block title="Active tokens" expanded>
      <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
      <gl-table v-else :items="tokens" :fields="fields" show-empty empty-text="This user has no active personal access tokens." stacked="md">
        <template #cell(scopes)="{ item }">{{ item.scopes.join(', ') }}</template>
        <template #cell(created_at)="{ item }"><time-ago :date="item.created_at" /></template>
        <template #cell(last_used_at)="{ item }"><time-ago v-if="item.last_used_at" :date="item.last_used_at" /><span v-else>Never</span></template>
        <template #cell(expires_at)="{ item }">{{ item.expires_at || 'Never' }}</template>
        <template #cell(state)="{ item }">
          <gl-badge :variant="item.active ? 'success' : 'neutral'">{{ item.revoked ? 'revoked' : item.active ? 'active' : 'expired' }}</gl-badge>
        </template>
        <template #cell(actions)="{ item }">
          <gl-button v-if="item.active" size="small" variant="danger" category="secondary" @click="revoke(item)">Revoke</gl-button>
        </template>
      </gl-table>
      <gl-button v-if="!showForm" class="gl-mt-4" icon="plus" @click="showForm = true">Add new token</gl-button>
      <gl-form v-else class="settings-add gl-max-w-limited" @submit.prevent="create">
        <h3 class="gl-mt-0 gl-text-base">Add a personal access token</h3>
        <gl-form-group label="Token name" label-for="tok-name">
          <gl-form-input id="tok-name" v-model="form.name" required />
        </gl-form-group>
        <gl-form-group label="Expiration date (optional)" label-for="tok-exp">
          <gl-form-input id="tok-exp" v-model="form.expires_at" type="date" :min="tomorrow" class="gl-w-20" />
        </gl-form-group>
        <gl-form-group label="Scopes">
          <gl-form-checkbox v-for="s in scopes" :key="s.value" v-model="form.scopes" :value="s.value">
            {{ s.value }}
            <template #help>{{ s.help }}</template>
          </gl-form-checkbox>
        </gl-form-group>
        <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!form.name.trim() || !form.scopes.length">Create token</gl-button>
        <gl-button class="gl-ml-2" @click="showForm = false">Cancel</gl-button>
      </gl-form>
    </settings-block>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlClipboardButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormInputGroup, GlLoadingIcon, GlTable } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import SettingsBlock from '../../components/SettingsBlock.vue';
import TimeAgo from '../../components/TimeAgo.vue';

export default {
  name: 'TokenSettings',
  components: { GlAlert, GlBadge, GlButton, GlClipboardButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormInputGroup, GlLoadingIcon, GlTable, SettingsBlock, TimeAgo },
  data: () => ({
    tokens: [], loading: true, saving: false, created: null, error: '', showForm: false,
    form: { name: '', expires_at: '', scopes: [] },
    scopes: [
      { value: 'api', help: 'Full read and write access to the API, including all repositories.' },
      { value: 'read_api', help: 'Read-only access to the API.' },
      { value: 'read_repository', help: 'Read-only access to repositories (git clone/pull).' },
      { value: 'write_repository', help: 'Read and write access to repositories (git push).' },
      { value: 'read_registry', help: 'Grants read-only (pull) access to container registry images.' },
      { value: 'write_registry', help: 'Grants read-write (push) access to container registry images.' },
    ],
    fields: [
      { key: 'name', label: 'Token name' },
      { key: 'scopes', label: 'Scopes' },
      { key: 'created_at', label: 'Created' },
      { key: 'last_used_at', label: 'Last used' },
      { key: 'expires_at', label: 'Expires' },
      { key: 'state', label: 'State' },
      { key: 'actions', label: '', tdClass: 'gl-text-right' },
    ],
  }),
  computed: {
    tomorrow() {
      return new Date(Date.now() + 86400000).toISOString().slice(0, 10);
    },
  },
  created() {
    document.title = 'Access tokens · gitrs';
    this.load();
  },
  methods: {
    async load() {
      this.loading = true;
      try {
        this.tokens = await api.get('/-/profile/tokens');
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async create() {
      this.saving = true;
      this.error = '';
      try {
        this.created = await api.post('/-/profile/tokens', { name: this.form.name.trim(), scopes: this.form.scopes, expires_at: this.form.expires_at || null });
        this.form = { name: '', expires_at: '', scopes: [] };
        this.showForm = false;
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
    async revoke(t) {
      if (!(await confirmAction({ title: 'Revoke token', body: `Revoke "${t.name}"? Clients using it stop working immediately.`, ok: 'Revoke' }))) return;
      try {
        await api.del(`/-/profile/tokens/${t.id}`);
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
