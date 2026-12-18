<template>
  <div class="page">
    <page-header title="SSH keys" description="Keys that verify the SSH signatures of your commits." />
    <gl-alert variant="info" :dismissible="false" class="gl-mb-4">
      gitrs has no SSH access: clone and push over HTTPS. SSH keys here are signing keys only. A commit signed with one of them
      (<code>git config gpg.format ssh</code>) shows as Verified when its committer email is one of your confirmed emails.
    </gl-alert>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <settings-block title="Your SSH keys" expanded>
      <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
      <gl-table v-else :items="keys" :fields="fields" show-empty empty-text="There are no SSH keys with access to your account." stacked="md">
        <template #cell(title)="{ item }">
          <div class="gl-font-bold">{{ item.title }}</div>
          <div class="gl-break-all gl-font-monospace gl-text-sm gl-text-subtle">{{ item.fingerprint_sha256 }}</div>
        </template>
        <template #cell(created_at)="{ item }"><time-ago :date="item.created_at" /></template>
        <template #cell(last_used_at)="{ item }"><time-ago v-if="item.last_used_at" :date="item.last_used_at" /><span v-else>Never</span></template>
        <template #cell(expires_at)="{ item }">{{ item.expires_at ? formatDay(item.expires_at) : 'Never' }}</template>
        <template #cell(actions)="{ item }">
          <gl-button size="small" icon="remove" variant="danger" category="secondary" :aria-label="`Delete ${item.title}`" title="Delete" @click="remove(item)" />
        </template>
      </gl-table>
      <gl-button v-if="!showForm" class="gl-mt-4" icon="plus" @click="showForm = true">Add new key</gl-button>
      <gl-form v-else class="settings-add gl-max-w-limited" @submit.prevent="add">
        <h3 class="gl-mt-0 gl-text-base">Add an SSH key</h3>
        <gl-form-group label="Key" label-for="ssh-key" description="Begins with ssh-ed25519, ssh-rsa, ecdsa-sha2-nistp256, sk-ssh-ed25519@openssh.com or similar.">
          <gl-form-textarea id="ssh-key" v-model="form.key" rows="4" class="gl-font-monospace" required />
        </gl-form-group>
        <gl-form-group label="Title (optional)" label-for="ssh-title" description="Defaults to the key's comment, usually user@host.">
          <gl-form-input id="ssh-title" v-model="form.title" />
        </gl-form-group>
        <gl-form-group label="Expiration date (optional)" label-for="ssh-exp">
          <gl-form-input id="ssh-exp" v-model="form.expires_at" type="date" :min="tomorrow" class="gl-w-20" />
        </gl-form-group>
        <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!form.key.trim()">Add key</gl-button>
        <gl-button class="gl-ml-2" @click="showForm = false">Cancel</gl-button>
      </gl-form>
    </settings-block>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormTextarea, GlLoadingIcon, GlTable } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import PageHeader from '../../components/PageHeader.vue';
import SettingsBlock from '../../components/SettingsBlock.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { formatDay } from '../../utils';

export default {
  name: 'SshKeySettings',
  components: { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormTextarea, GlLoadingIcon, GlTable, PageHeader, SettingsBlock, TimeAgo },
  data: () => ({
    keys: [], loading: true, saving: false, error: '', showForm: false,
    form: { key: '', title: '', expires_at: '' },
    fields: [
      { key: 'title', label: 'Key' },
      { key: 'created_at', label: 'Created' },
      { key: 'last_used_at', label: 'Last used' },
      { key: 'expires_at', label: 'Expires' },
      { key: 'actions', label: '', tdClass: 'gl-text-right' },
    ],
  }),
  computed: {
    tomorrow() {
      return new Date(Date.now() + 86400000).toISOString().slice(0, 10);
    },
  },
  created() {
    document.title = 'SSH keys · gitrs';
    this.load();
  },
  methods: {
    formatDay,
    async load() {
      try {
        this.keys = await api.get('/user/keys');
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async add() {
      this.saving = true;
      this.error = '';
      try {
        await api.post('/user/keys', { title: this.form.title.trim(), key: this.form.key.trim(), expires_at: this.form.expires_at || null, usage_type: 'signing' });
        this.form = { key: '', title: '', expires_at: '' };
        this.showForm = false;
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
    async remove(k) {
      if (!(await confirmAction({ title: 'Delete SSH key', body: `Delete "${k.title}"? Commits signed with it will show as Unverified.`, ok: 'Delete' }))) return;
      try {
        await api.del(`/user/keys/${k.id}`);
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
