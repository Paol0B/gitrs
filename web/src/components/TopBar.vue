<template>
  <header class="app-top">
    <button v-if="hasSidebar" type="button" class="app-top-btn app-sidebar-toggle" aria-label="Toggle navigation" @click="page.sidebarOpen = !page.sidebarOpen">
      <gl-icon name="sidebar" />
    </button>
    <router-link to="/" class="app-logo" aria-label="gitrs home">
      <app-logo :size="24" />
    </router-link>
    <router-link to="/explore/projects" class="app-top-link">Explore</router-link>
    <div class="app-top-search"><global-search ref="search" /></div>
    <div class="app-top-right">
      <template v-if="session.user">
        <gl-disclosure-dropdown :items="createItems" icon="plus" toggle-text="Create new…" text-sr-only category="tertiary" no-caret placement="bottom-end" />
        <router-link :to="dashboard('issues', 'assignee_username')" class="app-top-btn" title="Issues assigned to you" :aria-label="`Issues assigned to you, ${counts.issues} open`">
          <gl-icon name="issues" />
          <span v-if="counts.issues" class="app-top-count">{{ badge(counts.issues) }}</span>
        </router-link>
        <gl-disclosure-dropdown :items="mrItems" placement="bottom-end" toggle-text="Merge requests" text-sr-only no-caret category="tertiary">
          <template #toggle>
            <button type="button" class="app-top-btn" title="Merge requests" :aria-label="`Merge requests, ${counts.mrsAssigned + counts.mrsReview} open`">
              <gl-icon name="merge-request" />
              <span v-if="counts.mrsAssigned + counts.mrsReview" class="app-top-count">{{ badge(counts.mrsAssigned + counts.mrsReview) }}</span>
            </button>
          </template>
          <template #list-item="{ item }">
            <span class="gl-flex gl-items-center gl-justify-between gl-gap-3">{{ item.text }}<gl-badge variant="neutral">{{ item.count }}</gl-badge></span>
          </template>
        </gl-disclosure-dropdown>
        <router-link to="/dashboard/todos" class="app-top-btn" title="To-Do List" :aria-label="`To-Do List, ${counts.todos} pending`">
          <gl-icon name="todo-done" />
          <span v-if="counts.todos" class="app-top-count">{{ badge(counts.todos) }}</span>
        </router-link>
        <gl-disclosure-dropdown :items="menu" placement="bottom-end" toggle-text="User menu" text-sr-only no-caret category="tertiary">
          <template #toggle>
            <button type="button" class="app-top-btn app-avatar-btn" aria-label="User menu">
              <gl-avatar :size="24" :src="avatarSrc(session.user.avatar_url)" :entity-name="session.user.name || session.user.username" :entity-id="session.user.id" />
            </button>
          </template>
          <template #header>
            <div class="gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3">
              <div class="gl-font-bold">{{ session.user.name }} <status-emoji :user="session.user" /></div>
              <div class="gl-text-subtle">@{{ session.user.username }}</div>
            </div>
          </template>
        </gl-disclosure-dropdown>
        <set-status-modal v-model="statusOpen" />
      </template>
      <template v-else-if="$route.path !== '/users/sign_in'">
        <gl-button v-if="session.registrationOpen" size="small" category="tertiary" to="/users/sign_up">Register</gl-button>
        <gl-button size="small" :to="{ path: '/users/sign_in', query: { redirect: $route.fullPath } }">Sign in</gl-button>
      </template>
    </div>
  </header>
</template>

<script>
import { GlAvatar, GlBadge, GlButton, GlDisclosureDropdown, GlIcon } from '@gitlab/ui';
import { api } from '../api';
import { page } from '../page';
import { counts, dropPrivate, loadSession, refreshTodoCount, session } from '../session';
import { statusOf } from '../userStatus';
import { groupUrl } from '../paths';
import { accessLevel, ACCESS, avatarSrc, canParticipate, encSegments, groupLevel, projectUrl } from '../utils';
import AppLogo from './AppLogo.vue';
import GlobalSearch from './GlobalSearch.vue';
import SetStatusModal from './SetStatusModal.vue';
import StatusEmoji from './StatusEmoji.vue';

export default {
  name: 'TopBar',
  components: { AppLogo, GlAvatar, GlBadge, GlButton, GlDisclosureDropdown, GlIcon, GlobalSearch, SetStatusModal, StatusEmoji },
  props: { hasSidebar: { type: Boolean, default: false } },
  data: () => ({ session, counts, page, statusOpen: false }),
  computed: {
    mrItems() {
      return [
        { text: 'Assigned to you', count: counts.mrsAssigned, to: this.dashboard('merge_requests', 'assignee_username') },
        { text: 'Review requests for you', count: counts.mrsReview, to: this.dashboard('merge_requests', 'reviewer_username') },
      ];
    },
    createItems() {
      const groups = [];
      const p = page.project;
      if (p) {
        const level = accessLevel(p);
        const items = [];
        const branch = p.default_branch || 'main';
        if (level >= ACCESS.DEVELOPER) items.push({ text: 'New file', to: projectUrl(p, `/-/new/${encSegments(branch)}/`) });
        if (level >= ACCESS.DEVELOPER && !p.empty_repo) items.push({ text: 'New branch', to: { path: projectUrl(p, '/-/branches'), query: { new: '1' } } });
        if (p.issues_enabled !== false && canParticipate(p)) items.push({ text: 'New issue', to: projectUrl(p, '/-/issues/new') });
        if (p.merge_requests_enabled !== false && level >= ACCESS.DEVELOPER && !p.empty_repo) items.push({ text: 'New merge request', to: projectUrl(p, '/-/merge_requests/new') });
        if (level >= ACCESS.MAINTAINER) items.push({ text: 'Invite members', to: projectUrl(p, '/-/project_members') });
        if (level >= ACCESS.REPORTER) items.push({ text: 'New snippet', to: projectUrl(p, '/-/snippets/new') });
        if (items.length) groups.push({ name: 'In this project', items });
      }
      const g = page.group;
      if (g && groupLevel(g) >= ACCESS.MAINTAINER) {
        groups.push({
          name: 'In this group',
          items: [
            { text: 'New project', to: { path: '/projects/new', query: { namespace_id: g.id } } },
            { text: 'New subgroup', to: { path: '/groups/new', query: { parent_id: g.id } } },
            { text: 'Invite members', to: groupUrl(g, '/-/group_members') },
          ],
        });
      }
      groups.push({ name: 'In gitrs', items: [{ text: 'New project', to: '/projects/new' }, { text: 'New group', to: '/groups/new' }, { text: 'New snippet', to: '/-/snippets/new' }] });
      return groups;
    },
    menu() {
      const u = session.user;
      const s = statusOf(u.id);
      const groups = [
        {
          items: [
            { text: s && (s.emoji || s.message || s.availability === 'busy') ? 'Edit status' : 'Set status', action: () => (this.statusOpen = true) },
            { text: 'Your profile', to: `/${u.username}` },
            { text: 'Your groups', to: '/dashboard/groups' },
            { text: 'Edit profile', to: '/-/user_settings/profile' },
            { text: 'Preferences', to: '/-/user_settings/preferences' },
          ],
        },
      ];
      if (u.is_admin) groups.push({ bordered: true, items: [{ text: 'Admin area', to: '/admin/users' }] });
      groups.push({ bordered: true, items: [{ text: 'Sign out', action: this.signOut }] });
      return groups;
    },
  },
  watch: {
    $route: {
      handler() {
        refreshTodoCount();
      },
      immediate: true,
    },
  },
  methods: {
    avatarSrc,
    badge: (n) => (n > 99 ? '99+' : n),
    dashboard(kind, key) {
      return { path: `/dashboard/${kind}`, query: { [key]: session.user.username } };
    },
    focusSearch() {
      this.$refs.search.focus();
    },
    async signOut() {
      try {
        await api.post('/-/auth/logout');
        dropPrivate();
      } finally {
        await loadSession().catch(() => {});
        this.$router.push('/explore/projects').catch(() => {});
      }
    },
  },
};
</script>
