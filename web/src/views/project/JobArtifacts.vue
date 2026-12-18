<template>
  <div>
    <page-header title="Artifacts">
      <template #description>
        Files kept by <router-link :to="url(`/-/jobs/${jobId}`)">job #{{ jobId }}</router-link>. Files download when opened.
      </template>
      <template v-if="!(missing && !path)" #actions>
        <gl-button icon="download" :href="archiveUrl">Download artifacts archive</gl-button>
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <nav class="gl-mb-3 gl-flex gl-min-w-0 gl-flex-wrap gl-items-center gl-gap-1 gl-font-bold" aria-label="Path">
      <router-link :to="browseUrl('')">artifacts</router-link>
      <template v-for="(crumb, i) in crumbs">
        <span :key="`s${i}`" class="gl-text-subtle">/</span>
        <router-link v-if="i < crumbs.length - 1" :key="`c${i}`" :to="browseUrl(crumb.path)">{{ crumb.name }}</router-link>
        <span v-else :key="`c${i}`">{{ crumb.name }}</span>
      </template>
    </nav>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <empty-state v-else-if="missing" title="No artifacts here" description="The job has no artifacts archive, it expired, or this folder does not exist." />
    <gl-table v-else :items="entries" :fields="fields" show-empty empty-text="This folder is empty." stacked="md">
      <template #cell(name)="{ item }">
        <router-link v-if="item.type === 'tree'" :to="browseUrl(item.path)" class="gl-inline-flex gl-items-center gl-gap-2">
          <file-icon folder />{{ item.name }}
        </router-link>
        <a v-else :href="fileUrl(item.path)" download class="gl-inline-flex gl-items-center gl-gap-2">
          <file-icon :name="item.name" />{{ item.name }}
        </a>
      </template>
      <template #cell(size)="{ item }">{{ formatSize(item.size) }}</template>
    </gl-table>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlLoadingIcon, GlTable } from '@gitlab/ui';
import FileIcon from '../../components/FileIcon.vue';
import { api, apiUrl } from '../../api';
import { pathCrumbs } from '../../ci';
import EmptyState from '../../components/EmptyState.vue';
import PageHeader from '../../components/PageHeader.vue';
import { encSegments, formatSize, projectApi, projectUrl } from '../../utils';

// Folder listing of a job's artifacts archive; files are always served as downloads.
export default {
  name: 'ProjectJobArtifacts',
  components: { FileIcon, EmptyState, GlAlert, GlButton, GlLoadingIcon, GlTable, PageHeader },
  props: { project: { type: Object, required: true } },
  data: () => ({
    entries: [], loading: true, missing: false, error: '',
    fields: [
      { key: 'name', label: 'Name' },
      { key: 'size', label: 'Size', tdClass: 'gl-whitespace-nowrap' },
    ],
  }),
  computed: {
    jobId() {
      return this.$route.params.id;
    },
    path() {
      return (this.$route.params.path || '').replace(/^\/+|\/+$/g, '');
    },
    crumbs() {
      return pathCrumbs(this.path);
    },
    archiveUrl() {
      return apiUrl(projectApi(this.project, `/jobs/${this.jobId}/artifacts`));
    },
  },
  watch: {
    '$route.params': { handler: 'load', immediate: true },
  },
  methods: {
    formatSize,
    url(s) {
      return projectUrl(this.project, s);
    },
    browseUrl(path) {
      return this.url(`/-/jobs/${this.jobId}/artifacts/browse${path ? `/${encSegments(path)}` : ''}`);
    },
    fileUrl(path) {
      return apiUrl(projectApi(this.project, `/jobs/${this.jobId}/artifacts/${encSegments(path)}`));
    },
    async load() {
      this.loading = true;
      this.missing = false;
      try {
        this.entries = await api.get(projectApi(this.project, `/jobs/${this.jobId}/artifacts/tree`), { path: this.path });
      } catch (e) {
        if (e.status === 404) this.missing = true;
        else this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>
