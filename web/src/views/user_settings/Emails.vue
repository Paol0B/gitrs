<template>
  <div class="page">
    <page-header title="Emails" description="Addresses linked to your account. Only confirmed addresses attribute commits to you and can be your public or commit email." />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <settings-block
      title="Linked emails"
      description="Commits authored with a confirmed address show your avatar and link to your profile. Choose your public and commit email on the Profile page."
      expanded
    >
      <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
      <ul v-else class="app-list">
        <li v-if="!emails.length" class="gl-p-4 gl-text-subtle">No email addresses yet.</li>
        <li v-for="e in emails" :key="e.id" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-px-4 gl-py-3">
          <span class="gl-min-w-0 gl-grow gl-break-all">{{ e.email }}</span>
          <gl-badge v-if="e.confirmed_at" variant="success" icon="check-circle">Confirmed</gl-badge>
          <gl-badge v-else variant="warning">Unconfirmed</gl-badge>
          <gl-button size="small" icon="remove" variant="danger" category="secondary" :aria-label="`Remove ${e.email}`" title="Remove" @click="remove(e)" />
        </li>
      </ul>
      <gl-button v-if="!showForm" class="gl-mt-4" icon="plus" @click="showForm = true">Add email address</gl-button>
      <gl-form v-else class="settings-add" @submit.prevent="add">
        <p class="gl-text-subtle">
          gitrs sends no email, so there is no confirmation link. An address is confirmed when it matches the verified email of a
          single sign-on account you sign in with, when an administrator confirms it in Admin → Users, or right away if the
          administrator turned on automatic confirmation.
        </p>
        <div class="gl-flex gl-flex-wrap gl-items-end gl-gap-3">
          <gl-form-group label="Email" label-for="new-email" class="gl-mb-0 gl-grow">
            <gl-form-input id="new-email" v-model="email" type="email" required />
          </gl-form-group>
          <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!email.trim()">Add email address</gl-button>
          <gl-button @click="showForm = false">Cancel</gl-button>
        </div>
      </gl-form>
    </settings-block>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlForm, GlFormGroup, GlFormInput, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import { confirmAction } from '../../confirm';
import PageHeader from '../../components/PageHeader.vue';
import SettingsBlock from '../../components/SettingsBlock.vue';

export default {
  name: 'EmailSettings',
  components: { GlAlert, GlBadge, GlButton, GlForm, GlFormGroup, GlFormInput, GlLoadingIcon, PageHeader, SettingsBlock },
  data: () => ({ emails: [], email: '', loading: true, saving: false, error: '', showForm: false }),
  created() {
    document.title = 'Emails · gitrs';
    this.load();
  },
  methods: {
    async load() {
      try {
        this.emails = await api.get('/user/emails');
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
        await api.post('/user/emails', { email: this.email.trim() });
        this.email = '';
        this.showForm = false;
        await this.load();
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
    async remove(e) {
      if (!(await confirmAction({ title: 'Remove email', body: `Remove ${e.email}? Commits authored with it are no longer attributed to you.`, ok: 'Remove' }))) return;
      try {
        await api.del(`/user/emails/${e.id}`);
        await this.load();
      } catch (err) {
        this.error = err.message;
      }
    },
  },
};
</script>
