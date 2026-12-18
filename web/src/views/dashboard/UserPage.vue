<template>
  <div class="page">
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <not-found v-else-if="notFound" />
    <gl-loading-icon v-else-if="!user" size="md" class="gl-my-5" />
    <template v-else>
      <div class="gl-mb-5 gl-flex gl-items-start gl-gap-4">
        <gl-avatar :size="96" :src="avatarSrc(user.avatar_url)" :entity-name="user.name || user.username" :entity-id="user.id" />
        <div class="gl-min-w-0">
          <h1 class="gl-m-0 gl-text-size-h1">{{ user.name }}</h1>
          <p class="gl-m-0 gl-text-subtle">
            @{{ user.username }}<template v-if="user.pronouns"> · {{ user.pronouns }}</template><template v-if="user.created_at"> · member since {{ formatDay(user.created_at) }}</template>
          </p>
          <p v-if="status && (status.emoji || status.message || busy)" class="gl-mb-0 gl-mt-2 gl-flex gl-flex-wrap gl-items-center gl-gap-2">
            <status-emoji :status="status" />
            <span v-if="status.message">{{ status.message }}</span>
            <gl-badge v-if="busy" variant="warning">Busy</gl-badge>
          </p>
          <ul class="gl-m-0 gl-mt-2 gl-flex gl-list-none gl-flex-wrap gl-gap-x-5 gl-gap-y-1 gl-p-0 gl-text-subtle">
            <li v-if="user.location"><gl-icon name="location" /> {{ user.location }}</li>
            <li v-if="user.work_information"><gl-icon name="work" /> {{ user.work_information }}</li>
            <li v-if="website" class="gl-break-all"><gl-icon name="link" /> <a :href="website" target="_blank" rel="nofollow noopener noreferrer">{{ website.replace(/^https?:\/\//, '') }}</a></li>
            <li v-if="user.public_email"><gl-icon name="mail" /> <a :href="`mailto:${user.public_email}`">{{ user.public_email }}</a></li>
          </ul>
          <p v-if="user.bio" class="gl-mb-0 gl-mt-2">{{ user.bio }}</p>
        </div>
      </div>

      <contribution-calendar :user-id="user.id" />

      <div class="gl-mb-6 gl-grid gl-gap-x-6 lg:gl-grid-cols-2">
        <section v-for="s in recent" :key="s.title">
          <h2 class="gl-heading-3">{{ s.title }}</h2>
          <ul class="app-list">
            <li v-if="!s.items.length" class="gl-p-4 gl-text-subtle">{{ s.empty }}</li>
            <li v-for="i in s.items" :key="i.id" class="gl-px-4 gl-py-3">
              <router-link :to="localPath(i.web_url)" class="gl-font-bold gl-text-default">{{ i.title }}</router-link>
              <gl-badge v-if="i.state !== 'opened'" variant="neutral" class="gl-ml-2">{{ i.state }}</gl-badge>
              <div class="gl-text-sm gl-text-subtle">{{ i.references ? i.references.full : '' }} · opened <time-ago :date="i.created_at" /></div>
            </li>
          </ul>
        </section>
      </div>

      <nav-tabs :items="tabs" />
      <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
      <project-rows v-else :projects="projects" :empty="memberTab ? 'This user is not a member of any project you can see.' : 'This user has no projects you can see.'" />
      <pager :info="pageInfo" />

      <h2 class="gl-heading-3 gl-mt-6">Public keys</h2>
      <p class="gl-text-subtle">Keys this user signs commits with.</p>
      <ul class="app-list">
        <li v-if="!sshKeys.length && !gpgKeys.length" class="gl-p-4 gl-text-subtle">No public keys.</li>
        <li v-for="k in sshKeys" :key="`ssh-${k.id}`" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-px-4 gl-py-3">
          <gl-icon name="key" variant="subtle" />
          <div class="gl-min-w-0 gl-grow">
            <div><span class="gl-font-bold">{{ k.title }}</span> <gl-badge variant="neutral">SSH</gl-badge></div>
            <div class="gl-break-all gl-font-monospace gl-text-sm gl-text-subtle">{{ k.fingerprint_sha256 }}</div>
          </div>
          <gl-clipboard-button :text="k.key" title="Copy public key" size="small" category="tertiary" />
        </li>
        <li v-for="k in gpgKeys" :key="`gpg-${k.id}`" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-px-4 gl-py-3">
          <gl-icon name="key" variant="subtle" />
          <div class="gl-min-w-0 gl-grow">GPG key #{{ k.id }} <gl-badge variant="neutral">GPG</gl-badge> <span class="gl-text-sm gl-text-subtle">· added <time-ago :date="k.created_at" /></span></div>
          <gl-clipboard-button :text="k.key" title="Copy public key" size="small" category="tertiary" />
        </li>
      </ul>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlAvatar, GlBadge, GlClipboardButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import ContributionCalendar from '../../components/ContributionCalendar.vue';
import NavTabs from '../../components/NavTabs.vue';
import Pager from '../../components/Pager.vue';
import ProjectRows from '../../components/ProjectRows.vue';
import StatusEmoji from '../../components/StatusEmoji.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { isBusy } from '../../identity';
import { groupUrl } from '../../paths';
import { loadStatus, statusOf } from '../../userStatus';
import { avatarSrc, formatDay, localPath } from '../../utils';
import NotFound from '../NotFound.vue';

export default {
  name: 'UserPage',
  components: { ContributionCalendar, GlAlert, GlAvatar, GlBadge, GlClipboardButton, GlIcon, GlLoadingIcon, NavTabs, NotFound, Pager, ProjectRows, StatusEmoji, TimeAgo },
  data: () => ({
    user: null, issues: [], mrs: [], sshKeys: [], gpgKeys: [],
    projects: [], pageInfo: null, loading: false, notFound: false, error: '',
  }),
  computed: {
    memberTab() {
      return this.$route.query.tab === 'member';
    },
    tabs() {
      return [['', 'Personal projects'], ['member', 'Member of']].map(([t, text]) => ({ text, to: { query: { tab: t || undefined } }, active: (this.$route.query.tab || '') === t }));
    },
    status() {
      return statusOf(this.user.id) || null;
    },
    busy() {
      return isBusy(this.status);
    },
    // Profile data is user input: only http(s) links.
    website() {
      const w = this.user.website_url || '';
      return /^https?:\/\//i.test(w) ? w : '';
    },
    recent() {
      return [
        { title: 'Recent issues', items: this.issues, empty: 'No issues you can see.' },
        { title: 'Recent merge requests', items: this.mrs, empty: 'No merge requests you can see.' },
      ];
    },
  },
  watch: {
    $route: { handler: 'load', immediate: true },
  },
  methods: {
    avatarSrc,
    formatDay,
    localPath,
    async load() {
      const username = this.$route.params.user;
      this.error = '';
      this.notFound = false;
      try {
        if (!this.user || this.user.username !== username) {
          Object.assign(this, { user: null, issues: [], mrs: [], sshKeys: [], gpgKeys: [] });
          // Anonymous visitors cannot list users: a public group must still resolve.
          const found = await api.get('/users', { username }).catch((e) => e);
          if (!Array.isArray(found) || !found.length) {
            // Not a user: maybe a top-level group (/acme).
            const r = await api.get('/-/namespaces/resolve', { path: username }).catch(() => null);
            if (r && r.kind === 'group') this.$router.replace(groupUrl(r)).catch(() => {});
            else if (!Array.isArray(found)) throw found;
            else this.notFound = true;
            return;
          }
          this.user = await api.get(`/users/${found[0].id}`);
          document.title = `${this.user.name} · gitrs`;
          this.loadDetails(this.user.id);
        }
        this.loading = true;
        const path = this.memberTab ? `/-/users/${this.user.id}/member_projects` : `/users/${this.user.id}/projects`;
        const r = await api.page(path, { order_by: 'last_activity_at', page: this.$route.query.page || 1, per_page: 20 });
        this.projects = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    // Each section on its own: some need a signed-in viewer, and one failing must not hide the page.
    async loadDetails(id) {
      loadStatus(id);
      const recent = { author_id: id, scope: 'all', per_page: 5, order_by: 'created_at' };
      const [issues, mrs, ssh, gpg] = await Promise.allSettled([
        api.get('/issues', recent),
        api.get('/merge_requests', recent),
        api.get(`/users/${id}/keys`),
        api.get(`/users/${id}/gpg_keys`),
      ]);
      if (!this.user || this.user.id !== id) return;
      const ok = (r, empty) => (r.status === 'fulfilled' && r.value ? r.value : empty);
      this.issues = ok(issues, []);
      this.mrs = ok(mrs, []);
      this.sshKeys = ok(ssh, []);
      this.gpgKeys = ok(gpg, []);
    },
  },
};
</script>
