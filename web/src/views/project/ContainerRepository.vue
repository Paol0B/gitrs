<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="!repo && !error" size="md" class="gl-my-5" />
    <template v-if="repo">
      <page-header :title="repo.path">
        <template #description>
          {{ repo.tags_count }} {{ repo.tags_count === 1 ? 'tag' : 'tags' }} · created <time-ago :date="repo.created_at" />
        </template>
        <template v-if="canDelete" #actions>
          <gl-button variant="danger" category="secondary" @click="removeRepo">Delete image repository</gl-button>
        </template>
      </page-header>
      <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
      <gl-table v-else :items="tags" :fields="fields" show-empty empty-text="This image repository has no tags." stacked="md">
        <template #cell(name)="{ item }">
          <span class="gl-break-all gl-font-bold">{{ item.name }}</span>
          <gl-clipboard-button :text="`docker pull ${item.location}`" :title="`Copy docker pull ${item.location}`" size="small" category="tertiary" />
        </template>
        <template #cell(digest)="{ item }">
          <template v-if="info(item).digest">
            <code :title="info(item).digest">{{ info(item).digest.replace(/^sha256:/, '').slice(0, 12) }}</code>
            <gl-clipboard-button :text="info(item).digest" :title="`Copy the digest of ${item.name}`" size="small" category="tertiary" />
          </template>
        </template>
        <template #cell(size)="{ item }">{{ formatSize(info(item).total_size) }}</template>
        <template #cell(created_at)="{ item }"><time-ago v-if="info(item).created_at" :date="info(item).created_at" /></template>
        <template #cell(actions)="{ item }">
          <gl-button
            v-if="canDelete"
            size="small"
            icon="remove"
            variant="danger"
            category="secondary"
            :aria-label="`Delete tag ${item.name}`"
            title="Delete tag"
            @click="removeTag(item)"
          />
        </template>
      </gl-table>
      <pager :info="pageInfo" />
    </template>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlClipboardButton, GlLoadingIcon, GlTable } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import Pager from '../../components/Pager.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { confirmAction } from '../../confirm';
import { accessLevel, ACCESS, formatSize, projectApi, projectUrl } from '../../utils';

// /-/container_registry/:repository_id: the tags of one image repository; the details (digest, size,
// date) are fetched for the visible page of tags only.
export default {
  name: 'ProjectContainerRepository',
  components: { GlAlert, GlButton, GlClipboardButton, GlLoadingIcon, GlTable, PageHeader, Pager, TimeAgo },
  props: { project: { type: Object, required: true } },
  data: () => ({
    repo: null, tags: [], details: {}, pageInfo: null, loading: true, error: '',
    fields: [
      { key: 'name', label: 'Tag' },
      { key: 'digest', label: 'Digest' },
      { key: 'size', label: 'Size' },
      { key: 'created_at', label: 'Published' },
      { key: 'actions', label: '', tdClass: 'gl-text-right' },
    ],
  }),
  computed: {
    base() {
      return projectApi(this.project, `/registry/repositories/${this.$route.params.repository_id}`);
    },
    canDelete() {
      return accessLevel(this.project) >= ACCESS.MAINTAINER;
    },
  },
  watch: {
    '$route.query': 'loadTags',
  },
  async created() {
    try {
      // There is no single-repository endpoint: find it in the project's list.
      const repos = await api.all(projectApi(this.project, '/registry/repositories'), { tags_count: true });
      this.repo = repos.find((r) => String(r.id) === this.$route.params.repository_id) || null;
      if (!this.repo) {
        this.error = 'Image repository not found.';
        return;
      }
      document.title = `${this.repo.path} · Container registry · gitrs`;
      await this.loadTags();
    } catch (e) {
      this.error = e.message;
    }
  },
  methods: {
    formatSize,
    info(tag) {
      return this.details[tag.name] || {};
    },
    async loadTags() {
      if (!this.repo) return;
      this.loading = true;
      try {
        const r = await api.page(`${this.base}/tags`, { page: this.$route.query.page || 1, per_page: 20 });
        this.tags = r.items;
        this.pageInfo = r;
        const details = await Promise.all(r.items.map((t) => api.get(`${this.base}/tags/${encodeURIComponent(t.name)}`).then((d) => [t.name, d], () => [t.name, {}])));
        this.details = Object.fromEntries(details);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async removeTag(t) {
      if (!(await confirmAction({ title: 'Delete tag', body: `Delete the tag ${t.name}? Pulling ${t.location} stops working. This cannot be undone.`, ok: 'Delete tag' }))) return;
      try {
        await api.del(`${this.base}/tags/${encodeURIComponent(t.name)}`);
        this.repo = { ...this.repo, tags_count: this.repo.tags_count - 1 };
        await this.loadTags();
      } catch (e) {
        this.error = e.message;
      }
    },
    async removeRepo() {
      const r = this.repo;
      if (!(await confirmAction({ title: 'Delete image repository', body: `Delete ${r.path} and all its tags? This cannot be undone.`, ok: 'Delete image repository' }))) return;
      try {
        await api.del(this.base);
        this.$router.push(projectUrl(this.project, '/-/container_registry')).catch(() => {});
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
