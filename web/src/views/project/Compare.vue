<template>
  <div>
    <h1 class="gl-mt-0 gl-text-size-h1">Compare revisions</h1>
    <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3">
      <span class="gl-text-subtle">Source</span>
      <ref-selector v-model="to" :project="project" placeholder="Select source" />
      <span class="gl-text-subtle">Target</span>
      <ref-selector v-model="from" :project="project" placeholder="Select target" />
      <gl-button variant="confirm" :disabled="!from || !to" @click="go">Compare</gl-button>
      <gl-button v-if="from && to" @click="swap">Swap revisions</gl-button>
      <gl-button v-if="result && canCreateMr" :to="mrUrl">Create merge request</gl-button>
    </div>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="loading" size="md" class="gl-my-5" />
    <template v-else-if="result">
      <p v-if="result.compare_same_ref" class="gl-text-subtle">These are the same revision.</p>
      <p v-else-if="result.compare_timeout" class="gl-text-subtle">The comparison timed out; the result may be incomplete.</p>
      <h2 class="gl-heading-3">Commits ({{ result.commits.length }})</h2>
      <commit-list :commits="[...result.commits].reverse()" :project="project" />
      <h2 class="gl-heading-3">Changes ({{ result.diffs.length }})</h2>
      <diff-file
        v-for="file in result.diffs"
        :key="file.new_path + file.old_path"
        :file="file"
        :project="project"
        :view-url="file.deleted_file ? null : blobUrl(file.new_path)"
      />
    </template>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import CommitList from '../../components/CommitList.vue';
import DiffFile from '../../components/DiffFile.vue';
import RefSelector from '../../components/RefSelector.vue';
import { accessLevel, ACCESS, encSegments, projectApi, projectUrl, refUrl } from '../../utils';

// /-/compare/<target>...<source>: changes in source since the merge base with target.
export default {
  name: 'ProjectCompare',
  components: { CommitList, DiffFile, GlAlert, GlButton, GlLoadingIcon, RefSelector },
  props: { project: { type: Object, required: true } },
  data: () => ({ from: '', to: '', result: null, loading: false, error: '' }),
  computed: {
    canCreateMr() {
      return accessLevel(this.project) >= ACCESS.DEVELOPER && this.project.merge_requests_enabled !== false;
    },
    mrUrl() {
      return {
        path: projectUrl(this.project, '/-/merge_requests/new'),
        query: { 'merge_request[source_branch]': this.to, 'merge_request[target_branch]': this.from },
      };
    },
  },
  watch: {
    '$route.params.spec': { handler: 'load', immediate: true },
  },
  methods: {
    blobUrl(path) {
      return refUrl(this.project, 'blob', this.to, path);
    },
    go() {
      this.$router.push(projectUrl(this.project, `/-/compare/${encSegments(this.from)}...${encSegments(this.to)}`)).catch(() => {});
    },
    swap() {
      [this.from, this.to] = [this.to, this.from];
    },
    async load() {
      const spec = this.$route.params.spec || '';
      const i = spec.indexOf('...');
      this.result = null;
      this.error = '';
      if (i < 0) {
        this.from = this.$route.query.from || this.project.default_branch || '';
        this.to = this.$route.query.to || '';
        return;
      }
      this.from = spec.slice(0, i);
      this.to = spec.slice(i + 3);
      this.loading = true;
      try {
        const r = await api.get(projectApi(this.project, '/repository/compare'), { from: this.from, to: this.to, straight: false });
        this.result = Object.freeze(r);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>
