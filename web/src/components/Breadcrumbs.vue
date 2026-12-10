<template>
  <!-- Same markup and classes as GlBreadcrumb, without its overflow/resize machinery. -->
  <nav v-if="items.length" class="gl-breadcrumbs app-breadcrumbs" aria-label="Breadcrumb">
    <gl-avatar v-if="entity" :size="16" shape="rect" :src="avatarSrc(entity.avatar_url)" :entity-name="entity.name" :entity-id="entity.id" aria-hidden="true" />
    <ol class="gl-breadcrumb-list breadcrumb">
      <li v-for="(item, i) in items" :key="i" class="gl-breadcrumb-item gl-breadcrumb-item-sm">
        <router-link :to="item.to" :aria-current="i === items.length - 1 ? 'page' : null">{{ item.text }}</router-link>
      </li>
    </ol>
  </nav>
</template>

<script>
import { GlAvatar } from '@gitlab/ui';
import { page } from '../page';
import { groupCrumbs, groupUrl, namespaceCrumbs } from '../paths';
import { avatarSrc, projectUrl } from '../utils';

// namespace levels / project (or group levels) / section / item, from the route's breadcrumb metadata (see router.js).
export default {
  name: 'Breadcrumbs',
  components: { GlAvatar },
  props: { ctx: { type: Object, required: true } },
  methods: { avatarSrc },
  computed: {
    entity() {
      return { project: page.project, group: page.group }[this.ctx.type] || null;
    },
    items() {
      const route = this.$route;
      const meta = route.meta || {};
      const p = page.project;
      const g = page.group;
      const out = [];
      let base = ''; // crumbPath is relative to the project or group page
      if (this.ctx.type === 'project') {
        if (!p) return [];
        base = projectUrl(p);
        out.push(...namespaceCrumbs(p), { text: p.name, to: base });
      } else if (this.ctx.type === 'group') {
        if (!g) return [];
        base = groupUrl(g);
        out.push(...groupCrumbs(g.full_path, g.full_name));
      } else {
        out.push({ text: this.ctx.label, to: this.ctx.home });
      }
      if (meta.crumb) {
        const rel = typeof meta.crumbPath === 'function' ? meta.crumbPath(p) : meta.crumbPath;
        out.push({ text: meta.crumb, to: rel ? `${base}${rel}` : route.path });
      }
      if (meta.detail) out.push({ text: meta.detail(route), to: route.fullPath });
      return out;
    },
  },
};
</script>
