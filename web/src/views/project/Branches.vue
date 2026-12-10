<template>
  <div>
    <page-header title="Branches" description="Development lines of this repository; protected branches restrict push and merge.">
      <template v-if="level >= 30" #actions>
        <gl-button variant="confirm" @click="showNew = true">New branch</gl-button>
      </template>
    </page-header>
    <filter-bar :value="$route.query.search || ''" placeholder="Filter by branch name" :storage-key="`branches-${project.id}`" @search="$router.replace({ query: { search: $event || undefined } }).catch(() => {})" />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <ul v-else class="app-list">
      <li v-if="!branches.length" class="gl-p-4 gl-text-subtle">No branches.</li>
      <li v-for="b in branches" :key="b.name" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3 last:gl-border-b-0">
        <div class="gl-min-w-0 gl-grow">
          <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-2">
            <gl-icon name="branch" variant="subtle" />
            <router-link :to="refUrl(project, 'tree', b.name)" class="gl-font-bold">{{ b.name }}</router-link>
            <gl-badge v-if="b.default" variant="neutral">default</gl-badge>
            <gl-badge v-if="b.protected" variant="success">protected</gl-badge>
            <gl-badge v-if="b.merged" variant="info">merged</gl-badge>
          </div>
          <div v-if="b.commit" class="gl-text-sm gl-text-subtle">
            <commit-author :commit="b.commit" /> ·
            <router-link :to="url(`/-/commit/${b.commit.id}`)" class="gl-font-monospace">{{ b.commit.short_id }}</router-link>
            · {{ b.commit.title }} · <time-ago :date="b.commit.committed_date" />
          </div>
        </div>
        <gl-button v-if="!b.default && level >= 30 && project.merge_requests_enabled !== false" size="small" :to="mrUrl(b)">Merge request</gl-button>
        <gl-button v-if="!b.default" size="small" :to="url(`/-/compare/${enc(project.default_branch)}...${enc(b.name)}`)">Compare</gl-button>
        <gl-button
          v-if="canDelete(b)"
          size="small"
          icon="remove"
          variant="danger"
          category="secondary"
          :aria-label="`Delete branch ${b.name}`"
          title="Delete branch"
          @click="remove(b)"
        />
      </li>
    </ul>
    <pager :info="pageInfo" />

    <gl-modal v-model="showNew" modal-id="new-branch" title="New branch" :action-primary="{ text: 'Create branch', attributes: { variant: 'confirm', loading: creating } }" :action-cancel="{ text: 'Cancel' }" @primary.prevent="create">
      <gl-form-group label="Branch name" label-for="branch-name">
        <gl-form-input id="branch-name" v-model="newName" />
      </gl-form-group>
      <gl-form-group label="Create from">
        <ref-selector v-model="newRef" :project="project" block />
      </gl-form-group>
      <p v-if="createError" class="gl-text-danger">{{ createError }}</p>
    </gl-modal>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlIcon, GlLoadingIcon, GlModal } from '@gitlab/ui';
import { api } from '../../api';
import CommitAuthor from '../../components/CommitAuthor.vue';
import PageHeader from '../../components/PageHeader.vue';
import FilterBar from '../../components/FilterBar.vue';
import { confirmAction } from '../../confirm';
import Pager from '../../components/Pager.vue';
import RefSelector from '../../components/RefSelector.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { invalidateRefs } from '../../refs';
import { accessLevel, ACCESS, encSegments, projectApi, projectUrl, refUrl } from '../../utils';

export default {
  name: 'ProjectBranches',
  components: { CommitAuthor, PageHeader, FilterBar, GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlIcon, GlLoadingIcon, GlModal, Pager, RefSelector, TimeAgo },
  props: { project: { type: Object, required: true } },
  data() {
    return {
      branches: [], pageInfo: null, loading: true, error: '',
      showNew: this.$route.query.new === '1', newName: '', newRef: this.$route.query.ref || this.project.default_branch || '', creating: false, createError: '', timer: null,
    };
  },
  computed: {
    level() {
      return accessLevel(this.project);
    },
  },
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  methods: {
    refUrl,
    enc: encSegments,
    url(s) {
      return projectUrl(this.project, s);
    },
    mrUrl(b) {
      return { path: this.url('/-/merge_requests/new'), query: { 'merge_request[source_branch]': b.name } };
    },
    canDelete(b) {
      return !b.default && this.level >= (b.protected ? ACCESS.MAINTAINER : ACCESS.DEVELOPER);
    },
    async load() {
      this.loading = true;
      try {
        const r = await api.page(projectApi(this.project, '/repository/branches'), { search: this.$route.query.search, page: this.$route.query.page || 1, per_page: 20 });
        this.branches = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async create() {
      this.creating = true;
      this.createError = '';
      try {
        const b = await api.post(projectApi(this.project, '/repository/branches'), { branch: this.newName.trim(), ref: this.newRef });
        invalidateRefs(this.project);
        this.showNew = false;
        this.$router.push(refUrl(this.project, 'tree', b.name)).catch(() => {});
      } catch (e) {
        this.createError = e.message;
      } finally {
        this.creating = false;
      }
    },
    async remove(b) {
      if (!(await confirmAction({ title: 'Delete branch', body: `Delete branch "${b.name}"? This cannot be undone.`, ok: 'Delete branch' }))) return;
      try {
        await api.del(projectApi(this.project, `/repository/branches/${encodeURIComponent(b.name)}`));
        invalidateRefs(this.project);
        this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
