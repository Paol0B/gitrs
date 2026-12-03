<template>
  <div>
    <page-header title="Releases" description="Versions of this project, with release notes and downloadable assets.">
      <template v-if="level >= 30" #actions>
        <gl-button variant="confirm" :to="url('/-/releases/new')">New release</gl-button>
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <p v-else-if="!releases.length" class="gl-text-subtle">No releases yet.</p>
    <div v-for="r in releases" :id="r.tag_name" :key="r.tag_name" class="gl-mb-5 gl-rounded-base gl-border-1 gl-border-solid gl-border-default">
      <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-bg-subtle gl-px-4 gl-py-3">
        <h2 class="gl-m-0 gl-grow gl-heading-3">{{ r.name || r.tag_name }}</h2>
        <template v-if="level >= 30">
          <gl-button size="small" icon="pencil" :to="url(`/-/releases/${encodeURIComponent(r.tag_name)}/edit`)">Edit</gl-button>
          <gl-button size="small" icon="remove" variant="danger" category="secondary" aria-label="Delete release" title="Delete release" @click="remove(r)" />
        </template>
      </div>
      <div class="gl-p-4">
        <p class="gl-flex gl-flex-wrap gl-items-center gl-gap-2 gl-text-subtle">
          <gl-icon name="tag" />
          <router-link :to="tagUrl(r.tag_name)" class="gl-font-monospace">{{ r.tag_name }}</router-link>
          <template v-if="r.commit">
            · <router-link :to="url(`/-/commit/${r.commit.id}`)" class="gl-font-monospace">{{ r.commit.short_id }}</router-link>
          </template>
          · released <time-ago :date="r.released_at || r.created_at" />
          <template v-if="r.author"> by <user-link :user="r.author" :size="16" /></template>
        </p>
        <div class="gl-mb-4">
          <div class="gl-mb-2 gl-font-bold">Assets</div>
          <ul class="gl-m-0 gl-pl-5">
            <li v-for="l in (r.assets && r.assets.links) || []" :key="l.id">
              <a :href="l.url" rel="noopener noreferrer">{{ l.name }}</a>
              <span class="gl-text-sm gl-text-subtle">({{ l.link_type || 'other' }})</span>
            </li>
            <li v-for="f in ['zip', 'tar.gz']" :key="f">
              <a :href="archiveUrl(project, r.tag_name, f)">Source code ({{ f }})</a>
            </li>
          </ul>
        </div>
        <markdown-view v-if="r.description" :text="r.description" :html="typeof r.description_html === 'string' ? r.description_html : null" :project-path="project.path_with_namespace" />
      </div>
    </div>
    <pager :info="pageInfo" />
  </div>
</template>

<script>
import { GlAlert, GlButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import { confirmAction } from '../../confirm';
import MarkdownView from '../../components/MarkdownView.vue';
import Pager from '../../components/Pager.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import UserLink from '../../components/UserLink.vue';
import { accessLevel, archiveUrl, projectApi, projectUrl, refUrl } from '../../utils';

export default {
  name: 'ProjectReleases',
  components: { PageHeader, GlAlert, GlButton, GlIcon, GlLoadingIcon, MarkdownView, Pager, TimeAgo, UserLink },
  props: { project: { type: Object, required: true } },
  data: () => ({ releases: [], pageInfo: null, loading: true, error: '' }),
  computed: {
    level() {
      return accessLevel(this.project);
    },
  },
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  methods: {
    archiveUrl,
    url(s) {
      return projectUrl(this.project, s);
    },
    tagUrl(tag) {
      return refUrl(this.project, 'tree', tag);
    },
    async load() {
      this.loading = true;
      try {
        const r = await api.page(projectApi(this.project, '/releases'), { include_html_description: true, page: this.$route.query.page || 1, per_page: 10 });
        this.releases = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async remove(r) {
      if (!(await confirmAction({ title: 'Delete release', body: `Delete release "${r.name || r.tag_name}"? The tag is kept.`, ok: 'Delete release' }))) return;
      try {
        await api.del(projectApi(this.project, `/releases/${encodeURIComponent(r.tag_name)}`));
        this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
