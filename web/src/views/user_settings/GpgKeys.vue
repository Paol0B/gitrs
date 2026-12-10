<template>
  <div class="page">
    <page-header title="GPG keys" description="Keys that verify the GPG signatures of your commits." />
    <gl-alert variant="info" :dismissible="false" class="gl-mb-4">
      A commit signed with one of these keys shows as Verified when its committer email is one of your confirmed emails and
      one of the key's identities.
    </gl-alert>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-form class="gl-mb-6 gl-max-w-limited gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-p-5" @submit.prevent="add">
      <h2 class="gl-mt-0 gl-heading-3">Add a GPG key</h2>
      <gl-form-group label="Key" label-for="gpg-key" description="The output of gpg --armor --export KEY_ID: begins with -----BEGIN PGP PUBLIC KEY BLOCK-----.">
        <gl-form-textarea id="gpg-key" v-model="key" rows="8" class="gl-font-monospace" required />
      </gl-form-group>
      <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!key.trim()">Add key</gl-button>
    </gl-form>

    <h2 class="gl-heading-3">Your GPG keys</h2>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <ul v-else class="app-list">
      <li v-if="!keys.length" class="gl-p-4 gl-text-subtle">There are no GPG keys associated with this account.</li>
      <li v-for="k in keys" :key="k.id" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-px-4 gl-py-3">
        <gl-icon name="key" variant="subtle" />
        <span class="gl-grow">GPG key #{{ k.id }} <span class="gl-text-sm gl-text-subtle">· added <time-ago :date="k.created_at" /></span></span>
        <gl-clipboard-button :text="k.key" title="Copy public key" size="small" category="tertiary" />
        <gl-button size="small" icon="remove" variant="danger" category="secondary" :aria-label="`Delete GPG key ${k.id}`" title="Delete" @click="remove(k)" />
      </li>
    </ul>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlClipboardButton, GlForm, GlFormGroup, GlFormTextarea, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import PageHeader from '../../components/PageHeader.vue';
import TimeAgo from '../../components/TimeAgo.vue';

export default {
  name: 'GpgKeySettings',
  components: { GlAlert, GlButton, GlClipboardButton, GlForm, GlFormGroup, GlFormTextarea, GlIcon, GlLoadingIcon, PageHeader, TimeAgo },
  data: () => ({ keys: [], key: '', loading: true, saving: false, error: '' }),
  created() {
    document.title = 'GPG keys · gitrs';
    this.load();
  },
  methods: {
    async load() {
      try {
        this.keys = await api.get('/user/gpg_keys');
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
        await api.post('/user/gpg_keys', { key: this.key.trim() });
        this.key = '';
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
    async remove(k) {
      if (!(await confirmAction({ title: 'Delete GPG key', body: `Delete GPG key #${k.id}? Commits signed with it will show as Unverified.`, ok: 'Delete' }))) return;
      try {
        await api.del(`/user/gpg_keys/${k.id}`);
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
