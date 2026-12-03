<template>
  <!-- Same markup and classes as GlBreadcrumb, without its overflow/resize machinery. -->
  <nav v-if="items.length" class="gl-breadcrumbs app-breadcrumbs" aria-label="Breadcrumb">
    <gl-avatar v-if="ctx.type === 'project' && project" :size="16" shape="rect" :src="avatarSrc(project.avatar_url)" :entity-name="project.name" :entity-id="project.id" aria-hidden="true" />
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
import { avatarSrc, projectUrl } from '../utils';

// namespace / project / section / item, from the route's breadcrumb metadata (see router.js).
export default {
  name: 'Breadcrumbs',
  components: { GlAvatar },
  props: { ctx: { type: Object, required: true } },
  methods: { avatarSrc },
  computed: {
    project() {
      return page.project;
    },
    items() {
      const route = this.$route;
      const meta = route.meta || {};
      const p = page.project;
      const out = [];
      if (this.ctx.type === 'project') {
        if (!p) return [];
        const [ns] = p.path_with_namespace.split('/');
        out.push({ text: ns, to: `/${ns}` }, { text: p.name, to: projectUrl(p) });
      } else {
        out.push({ text: this.ctx.label, to: this.ctx.home });
      }
      if (meta.crumb) {
        const rel = typeof meta.crumbPath === 'function' ? meta.crumbPath(p) : meta.crumbPath;
        out.push({ text: meta.crumb, to: rel ? (p ? projectUrl(p, rel) : rel) : route.path });
      }
      if (meta.detail) out.push({ text: meta.detail(route), to: route.fullPath });
      return out;
    },
  },
};
</script>
