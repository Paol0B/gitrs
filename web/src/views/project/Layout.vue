<template>
  <div v-if="loading" class="page"><gl-loading-icon size="lg" class="gl-mt-8" /></div>
  <div v-else-if="error" class="page">
    <gl-alert variant="danger" :dismissible="false">{{ error }}</gl-alert>
  </div>
  <not-found v-else-if="!project || hidden" />
  <div v-else class="page">
    <gl-alert v-if="denied" variant="warning" :dismissible="false">
      You don't have permission to access this page.
    </gl-alert>
    <router-view v-else :project="project" @project-updated="updated" />
  </div>
</template>

<script>
import { GlAlert, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import { page } from '../../page';
import { signInRoute } from '../../router';
import { session } from '../../session';
import { accessLevel, canParticipate } from '../../utils';
import NotFound from '../NotFound.vue';

// Loads the project from /:namespace/:project, publishes it to the shell (sidebar, breadcrumb)
// and passes it to child routes as a prop.
export default {
  name: 'ProjectLayout',
  components: { GlAlert, GlLoadingIcon, NotFound },
  data: () => ({ project: null, loading: true, error: '' }),
  computed: {
    fullPath() {
      return `${this.$route.params.namespace}/${this.$route.params.project}`;
    },
    meta() {
      return this.$route.meta || {};
    },
    hidden() {
      const f = this.meta.feature;
      return (f === 'issues' && this.project.issues_enabled === false) || (f === 'mrs' && this.project.merge_requests_enabled === false);
    },
    denied() {
      if (!this.project) return false;
      const level = accessLevel(this.project);
      return Boolean((this.meta.access && level < this.meta.access) || (this.meta.participate && !canParticipate(this.project)));
    },
  },
  watch: {
    fullPath: { handler: 'load', immediate: true },
    // Pages that need more rights than an anonymous visitor has: ask to sign in, like GitLab.
    denied(v) {
      if (v && !session.user) this.$router.replace(signInRoute(this.$route.fullPath)).catch(() => {});
    },
    project(p) {
      page.project = p;
    },
  },
  beforeDestroy() {
    page.project = null;
  },
  methods: {
    async load() {
      if (this.project && this.project.path_with_namespace === this.fullPath) return;
      this.loading = true;
      this.error = '';
      this.project = null;
      try {
        this.project = await api.get(`/projects/${encodeURIComponent(this.fullPath)}`);
        document.title = `${this.project.name_with_namespace || this.project.path_with_namespace} · gitrs`;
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
    // Children emit the PUT /projects/:id response; a renamed path moves the URL.
    updated(project) {
      const old = this.project.path_with_namespace;
      this.project = { ...this.project, ...project };
      if (project.path_with_namespace && project.path_with_namespace !== old) {
        this.$router.replace(this.$route.fullPath.replace(`/${old}`, `/${project.path_with_namespace}`)).catch(() => {});
      }
    },
  },
};
</script>
