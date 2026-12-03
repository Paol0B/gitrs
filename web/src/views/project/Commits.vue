<template>
  <div>
    <page-header title="Commits">
      <template #description>
        <path-breadcrumb v-if="ref && path" :project="project" :ref-name="ref" :path="path" link-last class="gl-font-normal" />
        <template v-else>History of <code>{{ ref }}</code>, newest first.</template>
      </template>
      <template v-if="ref" #actions>
        <ref-selector :value="ref" :project="project" toggle-class="gl-font-monospace" @input="switchRef" />
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
    <commit-list v-else :commits="commits" :project="project" />
    <pager :info="pageInfo" />
  </div>
</template>

<script>
import { GlAlert, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import CommitList from '../../components/CommitList.vue';
import PageHeader from '../../components/PageHeader.vue';
import Pager from '../../components/Pager.vue';
import PathBreadcrumb from '../../components/PathBreadcrumb.vue';
import RefSelector from '../../components/RefSelector.vue';
import { splitRefPath } from '../../refs';
import { projectApi, refUrl } from '../../utils';

export default {
  name: 'ProjectCommits',
  components: { PageHeader, CommitList, GlAlert, GlLoadingIcon, Pager, PathBreadcrumb, RefSelector },
  props: { project: { type: Object, required: true } },
  data: () => ({ ref: '', path: '', commits: [], pageInfo: null, loading: true, error: '' }),
  watch: {
    $route: { handler: 'load', immediate: true },
  },
  methods: {
    switchRef(ref) {
      this.$router.push(refUrl(this.project, 'commits', ref, this.path)).catch(() => {});
    },
    async load() {
      this.loading = true;
      this.error = '';
      const key = this.$route.fullPath;
      try {
        const { ref, path } = await splitRefPath(this.project, this.$route.params.refpath);
        this.ref = ref;
        this.path = path;
        const r = await api.page(projectApi(this.project, '/repository/commits'), {
          ref_name: ref,
          path,
          page: this.$route.query.page || 1,
          per_page: 30,
        });
        if (key !== this.$route.fullPath) return; // a newer navigation won
        this.commits = r.items;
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
