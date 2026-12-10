<template>
  <div v-if="loading" class="page"><gl-loading-icon size="lg" class="gl-mt-8" /></div>
  <div v-else-if="error" class="page">
    <gl-alert variant="danger" :dismissible="false">{{ error }}</gl-alert>
  </div>
  <not-found v-else-if="!group" />
  <div v-else class="page">
    <gl-alert v-if="denied" variant="warning" :dismissible="false">
      You don't have permission to access this page.
    </gl-alert>
    <router-view v-else :key="$route.params.iid" :group="group" @group-updated="updated" />
  </div>
</template>

<script>
import { GlAlert, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import { page } from '../../page';
import { signInRoute } from '../../router';
import { session } from '../../session';
import { groupLevel } from '../../utils';
import NotFound from '../NotFound.vue';

// Loads the group from /groups/<full path> with the user's role (`access_level`, which only
// /-/namespaces/resolve reports), publishes it to the shell and passes it to child routes as a prop.
export default {
  name: 'GroupLayout',
  components: { GlAlert, GlLoadingIcon, NotFound },
  data: () => ({ group: null, loading: true, error: '' }),
  computed: {
    fullPath() {
      return this.$route.params.group;
    },
    denied() {
      const access = (this.$route.meta || {}).access;
      return Boolean(this.group && access && groupLevel(this.group) < access);
    },
  },
  watch: {
    fullPath: { handler: 'load', immediate: true },
    denied(v) {
      if (v && !session.user) this.$router.replace(signInRoute(this.$route.fullPath)).catch(() => {});
    },
    group(g) {
      page.group = g;
    },
  },
  beforeDestroy() {
    page.group = null;
  },
  methods: {
    async load() {
      if (this.group && this.group.full_path === this.fullPath) return;
      this.loading = true;
      this.error = '';
      this.group = null;
      try {
        const [group, ns] = await Promise.all([
          api.get(`/groups/${encodeURIComponent(this.fullPath)}`, { with_projects: false }),
          api.get('/-/namespaces/resolve', { path: this.fullPath }),
        ]);
        this.group = { ...group, access_level: ns.access_level || 0 };
        document.title = `${group.full_name || group.full_path} · gitrs`;
      } catch (e) {
        if (e.status === 404 && !session.user) {
          this.$router.replace(signInRoute(this.$route.fullPath)).catch(() => {});
        } else if (e.status !== 404) {
          this.error = e.message;
        }
      } finally {
        this.loading = false;
      }
    },
    // Children emit the PUT /groups/:id response; a new path moves the URL.
    updated(group) {
      const old = this.group.full_path;
      this.group = { ...this.group, ...group };
      if (group.full_path && group.full_path !== old) {
        this.$router.replace(this.$route.fullPath.replace(`/groups/${old}`, `/groups/${group.full_path}`)).catch(() => {});
      }
    },
  },
};
</script>
