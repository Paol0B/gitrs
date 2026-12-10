<template>
  <div>
    <page-header title="Tags" description="Named points in the repository history, usually releases.">
      <template v-if="level >= 30" #actions>
        <gl-button variant="confirm" @click="showNew = true">New tag</gl-button>
      </template>
    </page-header>
    <filter-bar
      :value="$route.query.search || ''"
      placeholder="Filter by tag name"
      :storage-key="`tags-${project.id}`"
      :sort-options="[{ value: 'updated', text: 'Updated date' }, { value: 'name', text: 'Name' }]"
      :sort="$route.query.order_by || 'updated'"
      :direction="$route.query.sort || ($route.query.order_by === 'name' ? 'asc' : 'desc')"
      @search="$router.replace({ query: { ...$route.query, search: $event || undefined, page: undefined } }).catch(() => {})"
      @sort="$router.replace({ query: { ...$route.query, order_by: $event.sort, sort: $event.direction, page: undefined } }).catch(() => {})"
    />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <ul v-else class="app-list">
      <li v-if="!tags.length" class="gl-p-4 gl-text-subtle">No tags.</li>
      <li v-for="t in tags" :key="t.name" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3 last:gl-border-b-0">
        <div class="gl-min-w-0 gl-grow">
          <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-2">
            <gl-icon name="tag" variant="subtle" />
            <router-link :to="refUrl(project, 'tree', t.name)" class="gl-font-bold">{{ t.name }}</router-link>
            <router-link v-if="t.release" :to="url('/-/releases')"><gl-badge variant="info" icon="rocket">Release</gl-badge></router-link>
          </div>
          <div v-if="t.message" class="gl-text-sm">{{ t.message }}</div>
          <div v-if="t.commit" class="gl-text-sm gl-text-subtle">
            <commit-author :commit="t.commit" /> ·
            <router-link :to="url(`/-/commit/${t.commit.id}`)" class="gl-font-monospace">{{ t.commit.short_id }}</router-link>
            · {{ t.commit.title }} · <time-ago :date="t.created_at || t.commit.committed_date" />
          </div>
        </div>
        <gl-button size="small" icon="download" :href="archiveUrl(project, t.name, 'zip')">zip</gl-button>
        <gl-button size="small" icon="download" :href="archiveUrl(project, t.name, 'tar.gz')">tar.gz</gl-button>
        <gl-button v-if="level >= 30 && !t.release" size="small" :to="{ path: url('/-/releases/new'), query: { tag_name: t.name } }">Create release</gl-button>
        <gl-button
          v-if="level >= 30"
          size="small"
          icon="remove"
          variant="danger"
          category="secondary"
          :aria-label="`Delete tag ${t.name}`"
          title="Delete tag"
          @click="remove(t)"
        />
      </li>
    </ul>
    <pager :info="pageInfo" />

    <gl-modal v-model="showNew" modal-id="new-tag" title="New tag" :action-primary="{ text: 'Create tag', attributes: { variant: 'confirm', loading: creating } }" :action-cancel="{ text: 'Cancel' }" @primary.prevent="create">
      <gl-form-group label="Tag name" label-for="tag-name">
        <gl-form-input id="tag-name" v-model="newName" />
      </gl-form-group>
      <gl-form-group label="Create from">
        <ref-selector v-model="newRef" :project="project" block />
      </gl-form-group>
      <gl-form-group label="Message (optional, creates an annotated tag)" label-for="tag-message">
        <gl-form-textarea id="tag-message" v-model="newMessage" rows="3" />
      </gl-form-group>
      <p v-if="createError" class="gl-text-danger">{{ createError }}</p>
    </gl-modal>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlFormTextarea, GlIcon, GlLoadingIcon, GlModal } from '@gitlab/ui';
import { api } from '../../api';
import CommitAuthor from '../../components/CommitAuthor.vue';
import PageHeader from '../../components/PageHeader.vue';
import FilterBar from '../../components/FilterBar.vue';
import { confirmAction } from '../../confirm';
import Pager from '../../components/Pager.vue';
import RefSelector from '../../components/RefSelector.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { invalidateRefs } from '../../refs';
import { accessLevel, archiveUrl, compact, projectApi, projectUrl, refUrl } from '../../utils';

export default {
  name: 'ProjectTags',
  components: { CommitAuthor, PageHeader, FilterBar, GlAlert, GlBadge, GlButton, GlFormGroup, GlFormInput, GlFormTextarea, GlIcon, GlLoadingIcon, GlModal, Pager, RefSelector, TimeAgo },
  props: { project: { type: Object, required: true } },
  data() {
    return {
      tags: [], pageInfo: null, loading: true, error: '',
      showNew: this.$route.query.new === '1', newName: '', newRef: this.$route.query.ref || this.project.default_branch || '', newMessage: '', creating: false, createError: '',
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
    archiveUrl,
    url(s) {
      return projectUrl(this.project, s);
    },
    async load() {
      this.loading = true;
      try {
        const r = await api.page(projectApi(this.project, '/repository/tags'), { search: this.$route.query.search, order_by: this.$route.query.order_by, sort: this.$route.query.sort, page: this.$route.query.page || 1, per_page: 20 });
        this.tags = r.items;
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
        await api.post(projectApi(this.project, '/repository/tags'), compact({ tag_name: this.newName.trim(), ref: this.newRef, message: this.newMessage }));
        invalidateRefs(this.project);
        this.showNew = false;
        this.newName = '';
        this.newMessage = '';
        this.load();
      } catch (e) {
        this.createError = e.message;
      } finally {
        this.creating = false;
      }
    },
    async remove(t) {
      if (!(await confirmAction({ title: 'Delete tag', body: `Delete tag "${t.name}"? This cannot be undone.`, ok: 'Delete tag' }))) return;
      try {
        await api.del(projectApi(this.project, `/repository/tags/${encodeURIComponent(t.name)}`));
        invalidateRefs(this.project);
        this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
