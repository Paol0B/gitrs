<template>
  <empty-state v-if="!groups.length && !projects.length" illustration="projects" :title="empty" />
  <ul v-else class="app-list">
    <li v-for="r in rows" :key="r.key" class="list-row">
      <span v-if="r.depth" class="gl-shrink-0" :style="{ width: `${r.depth * 1.5}rem` }"></span>
      <template v-if="expandable">
        <gl-button
          v-if="r.group"
          category="tertiary"
          size="small"
          :icon="open[r.group.id] ? 'chevron-down' : 'chevron-right'"
          :loading="loadingId === r.group.id"
          :aria-expanded="String(Boolean(open[r.group.id]))"
          :aria-label="`${open[r.group.id] ? 'Collapse' : 'Expand'} ${r.group.name}`"
          @click="toggle(r.group)"
        />
        <span v-else class="gl-w-6 gl-shrink-0"></span>
      </template>
      <gl-avatar :size="32" shape="rect" :src="avatarSrc(r.item.avatar_url)" :entity-name="r.item.name" :entity-id="r.item.id" />
      <div class="list-row-main">
        <div class="list-row-title">
          <router-link :to="r.group ? groupUrl(r.group) : `/${r.item.path_with_namespace}`">{{ r.group && !expandable ? r.group.full_name : r.item.name }}</router-link>
          <gl-icon :name="visibilityOf(r.item).icon" :size="14" variant="subtle" :aria-label="visibilityOf(r.item).text" :title="visibilityOf(r.item).text" />
        </div>
        <div v-if="r.item.description" class="list-row-desc gl-truncate">{{ r.item.description }}</div>
      </div>
      <gl-icon :name="r.group ? 'subgroup' : 'project'" variant="subtle" :aria-label="r.group ? 'Group' : 'Project'" :title="r.group ? 'Group' : 'Project'" />
    </li>
  </ul>
</template>

<script>
import { GlAvatar, GlButton, GlIcon } from '@gitlab/ui';
import { api } from '../api';
import { groupUrl } from '../paths';
import { avatarSrc, groupApi, visibilityOf } from '../utils';
import EmptyState from './EmptyState.vue';

// Groups (and projects) as GitLab's "Subgroups and projects" tree: a group row expands to its
// subgroups and projects, loaded on first open. Not `expandable`: a flat list of full group names.
export default {
  name: 'GroupTree',
  components: { EmptyState, GlAvatar, GlButton, GlIcon },
  props: {
    groups: { type: Array, required: true },
    projects: { type: Array, default: () => [] },
    expandable: { type: Boolean, default: true },
    empty: { type: String, default: 'No groups found.' },
  },
  data: () => ({ children: {}, open: {}, loadingId: null }),
  computed: {
    rows() {
      const out = [];
      const add = (groups, projects, depth) => {
        groups.forEach((g) => {
          out.push({ key: `g${g.id}`, depth, group: g, item: g });
          const c = this.open[g.id] && this.children[g.id];
          if (c) add(c.groups, c.projects, depth + 1);
        });
        projects.forEach((p) => out.push({ key: `p${p.id}`, depth, item: p }));
      };
      add(this.groups, this.projects, 0);
      return out;
    },
  },
  methods: {
    avatarSrc,
    groupUrl,
    visibilityOf,
    async toggle(g) {
      if (!this.open[g.id] && !this.children[g.id]) {
        this.loadingId = g.id;
        try {
          const [groups, projects] = await Promise.all([api.all(groupApi(g, '/subgroups')), api.all(groupApi(g, '/projects'), { order_by: 'name', sort: 'asc' })]);
          this.children = { ...this.children, [g.id]: { groups, projects } };
        } catch {
          this.children = { ...this.children, [g.id]: { groups: [], projects: [] } };
        } finally {
          this.loadingId = null;
        }
      }
      this.open = { ...this.open, [g.id]: !this.open[g.id] };
    },
  },
};
</script>
