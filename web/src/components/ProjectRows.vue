<template>
  <empty-state v-if="!projects.length" illustration="projects" :title="empty" />
  <ul v-else class="app-list">
    <li v-for="p in projects" :key="p.id" class="list-row">
      <gl-avatar :size="32" :src="avatarSrc(p.avatar_url)" :entity-name="p.name" :entity-id="p.id" shape="rect" />
      <div class="list-row-main">
        <div class="list-row-title">
          <router-link :to="`/${p.path_with_namespace}`">{{ p.name_with_namespace || p.path_with_namespace }}</router-link>
          <gl-icon :name="visibility(p).icon" :size="14" variant="subtle" :aria-label="visibility(p).text" :title="visibility(p).text" />
          <gl-badge v-if="role(p)" variant="neutral">{{ role(p) }}</gl-badge>
        </div>
        <div v-if="p.description" class="list-row-desc gl-truncate">{{ p.description }}</div>
      </div>
      <div class="list-row-side">
        <div class="list-row-stats">
          <router-link
            v-if="p.open_issues_count !== undefined && p.issues_enabled !== false"
            :to="`/${p.path_with_namespace}/-/issues`"
            class="list-stat"
            :title="`${p.open_issues_count} open issues`"
          >
            <gl-icon name="issues" :size="14" />{{ p.open_issues_count }}
          </router-link>
        </div>
        <span>Updated <time-ago :date="p.last_activity_at || p.updated_at" /></span>
      </div>
      <gl-disclosure-dropdown :items="actions(p)" icon="ellipsis_v" toggle-text="Project actions" text-sr-only no-caret category="tertiary" size="small" placement="bottom-end" />
    </li>
  </ul>
</template>

<script>
import { GlAvatar, GlBadge, GlDisclosureDropdown, GlIcon } from '@gitlab/ui';
import { ACCESS_NAMES, avatarSrc, cloneUrl } from '../utils';
import EmptyState from './EmptyState.vue';
import TimeAgo from './TimeAgo.vue';

const VISIBILITY = {
  public: { icon: 'earth', text: 'Public' },
  internal: { icon: 'shield', text: 'Internal' },
  private: { icon: 'lock', text: 'Private' },
};

// GitLab-style project rows: square avatar, bold name + visibility icon, stats and time on the right.
export default {
  name: 'ProjectRows',
  components: { EmptyState, GlAvatar, GlBadge, GlDisclosureDropdown, GlIcon, TimeAgo },
  props: {
    projects: { type: Array, required: true },
    empty: { type: String, default: 'No projects found.' },
  },
  methods: {
    avatarSrc,
    visibility: (p) => VISIBILITY[p.visibility] || VISIBILITY.private,
    level: (p) => (p.permissions && p.permissions.project_access && p.permissions.project_access.access_level) || 0,
    role(p) {
      const l = this.level(p);
      return l ? ACCESS_NAMES[l] : '';
    },
    actions(p) {
      const items = [
        { text: 'Copy clone URL', action: () => navigator.clipboard.writeText(cloneUrl(p)) },
        { text: `Copy project ID: ${p.id}`, action: () => navigator.clipboard.writeText(String(p.id)) },
      ];
      if (this.level(p) >= 40) items.push({ text: 'Settings', to: `/${p.path_with_namespace}/-/settings/general` });
      return items;
    },
  },
};
</script>
