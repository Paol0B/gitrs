<template>
  <div>
    <page-header title="Container registry" description="Container images of this project, pushed with docker or podman.">
      <template v-if="repos.length" #actions>
        <gl-button :icon="help ? 'chevron-down' : 'chevron-right'" :aria-expanded="String(help)" @click="help = !help">CLI commands</gl-button>
      </template>
    </page-header>
    <command-blocks v-if="help && repos.length" :blocks="commands" class="gl-mb-5" />
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <template v-else-if="!repos.length">
      <empty-state illustration="packages" title="There are no container images stored for this project" description="Push an image with the commands below." />
      <command-blocks :blocks="commands" class="gl-mx-auto gl-max-w-limited" />
    </template>
    <ul v-else class="app-list">
      <li v-for="r in repos" :key="r.id" class="list-row">
        <gl-icon name="container-image" variant="subtle" />
        <div class="list-row-main">
          <div class="list-row-title">
            <router-link :to="url(`/-/container_registry/${r.id}`)" class="gl-break-all">{{ r.path }}</router-link>
            <gl-clipboard-button :text="r.location" :title="`Copy the image path ${r.location}`" size="small" category="tertiary" />
          </div>
          <div class="list-row-meta">{{ r.tags_count }} {{ r.tags_count === 1 ? 'tag' : 'tags' }} · created <time-ago :date="r.created_at" /></div>
        </div>
        <gl-button
          v-if="canDelete"
          size="small"
          icon="remove"
          variant="danger"
          category="secondary"
          :aria-label="`Delete image repository ${r.path}`"
          title="Delete image repository"
          @click="remove(r)"
        />
      </li>
    </ul>
    <pager :info="pageInfo" />
  </div>
</template>

<script>
import { GlAlert, GlButton, GlClipboardButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import CommandBlocks from '../../components/CommandBlocks.vue';
import EmptyState from '../../components/EmptyState.vue';
import PageHeader from '../../components/PageHeader.vue';
import Pager from '../../components/Pager.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { confirmAction } from '../../confirm';
import { registryCommands } from '../../packages';
import { accessLevel, ACCESS, projectApi, projectUrl } from '../../utils';

// /-/container_registry: the project's image repositories, with the docker commands to push one.
export default {
  name: 'ProjectContainerRegistry',
  components: { CommandBlocks, EmptyState, GlAlert, GlButton, GlClipboardButton, GlIcon, GlLoadingIcon, PageHeader, Pager, TimeAgo },
  props: { project: { type: Object, required: true } },
  data: () => ({ repos: [], pageInfo: null, loading: true, error: '', help: false }),
  computed: {
    commands() {
      return registryCommands(this.project.container_registry_image_prefix || '<registry>/<project path>');
    },
    canDelete() {
      return accessLevel(this.project) >= ACCESS.MAINTAINER;
    },
  },
  watch: {
    '$route.query': { handler: 'load', immediate: true },
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    async load() {
      document.title = `Container registry · ${this.project.name_with_namespace || this.project.path_with_namespace} · gitrs`;
      this.loading = true;
      this.error = '';
      try {
        const r = await api.page(projectApi(this.project, '/registry/repositories'), { tags_count: true, page: this.$route.query.page || 1, per_page: 20 });
        this.repos = r.items;
        this.pageInfo = r;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    async remove(r) {
      const body = `Delete ${r.path} and its ${r.tags_count} ${r.tags_count === 1 ? 'tag' : 'tags'}? Pulling them stops working. This cannot be undone.`;
      if (!(await confirmAction({ title: 'Delete image repository', body, ok: 'Delete image repository' }))) return;
      try {
        await api.del(projectApi(this.project, `/registry/repositories/${r.id}`));
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
