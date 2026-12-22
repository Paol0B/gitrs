<template>
  <div class="page">
    <page-header title="Users" description="Accounts on this instance. New users and password resets get a one-time enrollment link.">
      <template #actions>
        <gl-button variant="confirm" @click="openCreate">New user</gl-button>
      </template>
    </page-header>
    <filter-bar :value="$route.query.search || ''" placeholder="Search by username or name" storage-key="admin-users" @search="$router.replace({ query: { search: $event || undefined } }).catch(() => {})" />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="link" variant="success" :title="link.title" class="gl-mb-4" @dismiss="link = null">
      <p>Send this one-time link to the user. It is valid for 24 hours and shown only now.</p>
      <gl-form-input-group :value="link.url" readonly select-on-click>
        <template #append><gl-clipboard-button :text="link.url" title="Copy link" /></template>
      </gl-form-input-group>
    </gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <gl-table v-else :items="users" :fields="fields" show-empty empty-text="No users found." stacked="md">
      <template #cell(user)="{ item }">
        <user-link :user="item" show-username />
        <gl-badge v-if="item.is_admin" variant="info" class="gl-ml-2">Admin</gl-badge>
        <gl-badge v-if="session.user.id === item.id" variant="neutral" class="gl-ml-1">It's you!</gl-badge>
      </template>
      <template #cell(state)="{ item }">
        <gl-badge :variant="{ active: 'success', blocked: 'danger' }[item.state] || 'warning'">{{ item.state }}</gl-badge>
      </template>
      <template #cell(auth)="{ item }">
        <span class="gl-text-sm">
          {{ [item.has_password && 'password', item.totp_enabled && 'TOTP', item.passkeys && `${item.passkeys} passkey${item.passkeys > 1 ? 's' : ''}`].filter(Boolean).join(', ') || 'none' }}
        </span>
      </template>
      <template #cell(created_at)="{ item }"><time-ago :date="item.created_at" /></template>
      <template #cell(last_activity_on)="{ item }">{{ item.last_activity_on || 'Never' }}</template>
      <template #cell(actions)="{ item }">
        <gl-disclosure-dropdown :items="actions(item)" icon="ellipsis_v" text-sr-only toggle-text="User actions" category="tertiary" no-caret placement="bottom-end" />
      </template>
    </gl-table>
    <pager :info="pageInfo" />

    <gl-modal v-model="showCreate" modal-id="new-user" title="New user" :action-primary="{ text: 'Create user', attributes: { variant: 'confirm', loading: creating } }" :action-cancel="{ text: 'Cancel' }" @primary.prevent="create">
      <p class="gl-text-subtle">The user sets a password (and optional second factors) through a one-time enrollment link.</p>
      <gl-form-group label="Name" label-for="u-name"><gl-form-input id="u-name" v-model="form.name" /></gl-form-group>
      <gl-form-group label="Username" label-for="u-username"><gl-form-input id="u-username" v-model="form.username" /></gl-form-group>
      <gl-form-checkbox v-model="form.is_admin">Administrator</gl-form-checkbox>
      <p v-if="createError" class="gl-mt-3 gl-text-danger">{{ createError }}</p>
    </gl-modal>

    <gl-modal v-model="showEmails" modal-id="user-emails" :title="emailsUser ? `Emails of ${emailsUser.username}` : 'Emails'" :action-cancel="{ text: 'Close' }">
      <p class="gl-text-subtle">gitrs sends no confirmation email. Confirm an address only if you know it belongs to this user: their commits with it are then attributed to them.</p>
      <gl-loading-icon v-if="emails === null" size="md" class="gl-my-5" />
      <ul v-else class="app-list">
        <li v-if="!emails.length" class="gl-p-4 gl-text-subtle">This user has no email addresses.</li>
        <li v-for="e in emails" :key="e.id" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-px-4 gl-py-3">
          <span class="gl-min-w-0 gl-grow gl-break-all">{{ e.email }}</span>
          <gl-badge v-if="e.confirmed_at" variant="success" icon="check-circle">Confirmed</gl-badge>
          <gl-button v-else size="small" variant="confirm" category="secondary" @click="confirmEmail(e)">Confirm</gl-button>
        </li>
      </ul>
      <p v-if="emailsError" class="gl-mt-3 gl-text-danger">{{ emailsError }}</p>
    </gl-modal>
  </div>
</template>

<script>
import {
  GlAlert, GlBadge, GlButton, GlClipboardButton, GlDisclosureDropdown, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormInputGroup, GlLoadingIcon, GlModal, GlTable,
} from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import FilterBar from '../../components/FilterBar.vue';
import { confirmAction } from '../../confirm';
import Pager from '../../components/Pager.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { session } from '../../session';

export default {
  name: 'AdminUsers',
  components: {
    FilterBar, GlAlert, GlBadge, GlButton, GlClipboardButton, GlDisclosureDropdown, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormInputGroup, GlLoadingIcon, GlModal, GlTable, PageHeader, Pager, TimeAgo, UserLink,
  },
  data() {
    return {
      session, users: [], pageInfo: null, loading: true, error: '', link: null,
      showCreate: false, form: {}, creating: false, createError: '',
      showEmails: false, emailsUser: null, emails: null, emailsError: '',
      fields: [
        { key: 'user', label: 'Name' },
        { key: 'state', label: 'State' },
        { key: 'auth', label: 'Credentials' },
        { key: 'created_at', label: 'Created' },
        { key: 'last_activity_on', label: 'Last activity' },
        { key: 'actions', label: '', tdClass: 'gl-text-right' },
      ],
    };
  },
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  methods: {
    async load() {
      document.title = 'Users · Admin · gitrs';
      this.loading = true;
      try {
        const r = await api.page('/-/admin/users', { search: this.$route.query.search, page: this.$route.query.page || 1, per_page: 20 });
        this.users = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    actions(u) {
      const self = session.user.id === u.id;
      const items = [{ text: 'Emails', action: () => this.openEmails(u) }, { text: 'Create password reset link', action: () => this.resetLink(u) }];
      if (!self) {
        items.push(
          { text: u.state === 'blocked' ? 'Unblock' : 'Block', action: () => this.update(u, { state: u.state === 'blocked' ? 'active' : 'blocked' }, u.state === 'blocked' ? null : `Block ${u.username}? They are signed out and can no longer sign in or use tokens.`) },
          { text: u.is_admin ? 'Remove admin rights' : 'Make administrator', action: () => this.update(u, { is_admin: !u.is_admin }, null) },
          { text: 'Delete user', variant: 'danger', action: () => this.remove(u) },
        );
      }
      return items;
    },
    async update(u, patch, warning) {
      if (warning && !(await confirmAction({ title: 'Confirm', body: warning, ok: 'Confirm' }))) return;
      try {
        await api.put(`/-/admin/users/${u.id}`, patch);
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
    async resetLink(u) {
      if (!(await confirmAction({ title: 'Create reset link', body: `Create a one-time link for ${u.username}? When used, it replaces their current password and removes their sessions, tokens, passkeys, authenticator app, recovery codes and linked sign-in providers.`, ok: 'Create link', danger: false }))) return;
      try {
        const r = await api.post(`/-/admin/users/${u.id}/reset_link`);
        this.link = { title: `Password reset link for ${u.username}`, url: r.enroll_url };
      } catch (e) {
        this.error = e.message;
      }
    },
    async remove(u) {
      if (!(await confirmAction({ title: 'Delete user', body: `Delete ${u.username}? Users who own projects cannot be deleted until the projects are removed.`, ok: 'Delete user' }))) return;
      try {
        await api.del(`/-/admin/users/${u.id}`);
        await this.load();
      } catch (e) {
        this.error = e.status === 409 ? `${u.username} still owns projects: ${e.message}` : e.message;
      }
    },
    async openEmails(u) {
      this.emailsUser = u;
      this.emails = null;
      this.emailsError = '';
      this.showEmails = true;
      try {
        this.emails = await api.get(`/-/admin/users/${u.id}/emails`);
      } catch (e) {
        this.emails = [];
        this.emailsError = e.message;
      }
    },
    async confirmEmail(e) {
      this.emailsError = '';
      try {
        await api.post(`/-/admin/users/${this.emailsUser.id}/emails/${e.id}/confirm`);
        this.emails = await api.get(`/-/admin/users/${this.emailsUser.id}/emails`);
      } catch (err) {
        this.emailsError = err.message;
      }
    },
    openCreate() {
      this.form = { name: '', username: '', is_admin: false };
      this.createError = '';
      this.showCreate = true;
    },
    async create() {
      this.creating = true;
      this.createError = '';
      try {
        const r = await api.post('/-/admin/users', { ...this.form, username: this.form.username.trim(), name: this.form.name.trim() });
        this.showCreate = false;
        this.link = { title: `Enrollment link for ${r.user.username}`, url: r.enroll_url };
        await this.load();
      } catch (e) {
        this.createError = e.message;
      } finally {
        this.creating = false;
      }
    },
  },
};
</script>
