<template>
  <div class="page">
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <not-found v-else-if="notFound" />
    <gl-loading-icon v-else-if="!user" size="md" class="gl-my-5" />
    <template v-else>
      <div class="gl-mb-5 gl-flex gl-items-center gl-gap-4">
        <gl-avatar :size="96" :src="avatarSrc(user.avatar_url)" :entity-name="user.name || user.username" :entity-id="user.id" />
        <div>
          <h1 class="gl-m-0 gl-text-size-h1">{{ user.name }}</h1>
          <p class="gl-m-0 gl-text-subtle">@{{ user.username }}<template v-if="user.created_at"> · member since {{ formatDay(user.created_at) }}</template></p>
          <p v-if="user.public_email" class="gl-m-0"><a :href="`mailto:${user.public_email}`">{{ user.public_email }}</a></p>
          <p v-if="user.bio" class="gl-mb-0 gl-mt-2">{{ user.bio }}</p>
        </div>
      </div>
      <h2 class="gl-text-size-h2">Projects</h2>
      <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
      <project-rows v-else :projects="projects" empty="This user has no projects you can see." />
      <pager :info="pageInfo" />
    </template>
  </div>
</template>

<script>
import { GlAlert, GlAvatar, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import Pager from '../../components/Pager.vue';
import ProjectRows from '../../components/ProjectRows.vue';
import { avatarSrc, formatDay } from '../../utils';
import NotFound from '../NotFound.vue';

export default {
  name: 'UserPage',
  components: { GlAlert, GlAvatar, GlLoadingIcon, NotFound, Pager, ProjectRows },
  data: () => ({ user: null, projects: [], pageInfo: null, loading: false, notFound: false, error: '' }),
  watch: {
    $route: { handler: 'load', immediate: true },
  },
  methods: {
    avatarSrc,
    formatDay,
    async load() {
      const username = this.$route.params.user;
      this.error = '';
      this.notFound = false;
      try {
        if (!this.user || this.user.username !== username) {
          this.user = null;
          const found = await api.get('/users', { username });
          if (!found.length) {
            this.notFound = true;
            return;
          }
          this.user = await api.get(`/users/${found[0].id}`);
          document.title = `${this.user.name} · gitrs`;
        }
        this.loading = true;
        const r = await api.page(`/users/${this.user.id}/projects`, { order_by: 'last_activity_at', page: this.$route.query.page || 1, per_page: 20 });
        this.projects = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>
