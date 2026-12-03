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
        <router-link to="/dashboard/todos" class="app-top-btn" title="To-Do List" :aria-label="`To-Do List, ${counts.todos} pending`">
          <gl-icon name="todo-done" />
          <span v-if="counts.todos" class="app-top-count">{{ counts.todos > 99 ? '99+' : counts.todos }}</span>
        </router-link>
        <gl-disclosure-dropdown :items="menu" placement="bottom-end" toggle-text="User menu" text-sr-only no-caret category="tertiary">
          <template #toggle>
            <button type="button" class="app-top-btn app-avatar-btn" aria-label="User menu">
              <gl-avatar :size="24" :src="avatarSrc(session.user.avatar_url)" :entity-name="session.user.name || session.user.username" :entity-id="session.user.id" />
            </button>
          </template>
          <template #header>
            <div class="gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3">
              <div class="gl-font-bold">{{ session.user.name }}</div>
              <div class="gl-text-subtle">@{{ session.user.username }}</div>
            </div>
          </template>
        </gl-disclosure-dropdown>
      </template>
      <template v-else-if="$route.path !== '/users/sign_in'">
        <gl-button v-if="session.registrationOpen" size="small" category="tertiary" to="/users/sign_up">Register</gl-button>
        <gl-button size="small" :to="{ path: '/users/sign_in', query: { redirect: $route.fullPath } }">Sign in</gl-button>
      </template>
    </div>
  </header>
</template>

<script>
import { GlAvatar, GlButton, GlDisclosureDropdown, GlIcon } from '@gitlab/ui';
import { api } from '../api';
import { page } from '../page';
import { counts, loadSession, refreshTodoCount, session } from '../session';
import { accessLevel, ACCESS, avatarSrc, canParticipate, encSegments, projectUrl } from '../utils';
import AppLogo from './AppLogo.vue';
import GlobalSearch from './GlobalSearch.vue';

export default {
  name: 'TopBar',
  components: { AppLogo, GlAvatar, GlButton, GlDisclosureDropdown, GlIcon, GlobalSearch },
  props: { hasSidebar: { type: Boolean, default: false } },
  data: () => ({ session, counts, page }),
  computed: {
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
        if (items.length) groups.push({ name: 'In this project', items });
      }
      groups.push({ name: 'In gitrs', items: [{ text: 'New project', to: '/projects/new' }] });
      return groups;
    },
    menu() {
      const u = session.user;
      const groups = [
        {
          items: [
            { text: 'Your profile', to: `/${u.username}` },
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
    focusSearch() {
      this.$refs.search.focus();
    },
    async signOut() {
      try {
        await api.post('/-/auth/logout');
      } finally {
        await loadSession().catch(() => {});
        this.$router.push('/explore/projects').catch(() => {});
      }
    },
  },
};
</script>
