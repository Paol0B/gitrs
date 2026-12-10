<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="!pkg && !error" size="md" class="gl-my-5" />
    <template v-if="pkg">
      <page-header :title="pkg.name">
        <template #description>
          <span class="gl-inline-flex gl-flex-wrap gl-items-center gl-gap-2">
            <gl-badge variant="neutral">{{ packageTypeName(pkg.package_type) }}</gl-badge>
            <span>{{ pkg.version }} · published <time-ago :date="pkg.created_at" /></span>
            <gl-badge v-if="pkg.status === 'hidden'" variant="warning">Yanked</gl-badge>
            <gl-badge v-for="t in pkg.tags || []" :key="t.name" variant="info" icon="tag">{{ t.name }}</gl-badge>
          </span>
        </template>
        <template v-if="canDelete" #actions>
          <gl-button variant="danger" category="secondary" @click="remove">Delete package</gl-button>
        </template>
      </page-header>

      <h2 class="gl-heading-3">Installation</h2>
      <command-blocks :blocks="instructions" />

      <h2 class="gl-heading-3 gl-mt-6">Files</h2>
      <gl-table :items="files" :fields="fields" show-empty empty-text="No files." stacked="md">
        <template #cell(file_name)="{ item }">
          <a :href="downloadUrl(item)" :download="item.file_name" class="gl-break-all">{{ item.file_name }}</a>
        </template>
        <template #cell(size)="{ item }">{{ formatSize(item.size) }}</template>
        <template #cell(sha256)="{ item }">
          <template v-if="item.file_sha256">
            <code :title="item.file_sha256">{{ item.file_sha256.slice(0, 12) }}</code>
            <gl-clipboard-button :text="item.file_sha256" :title="`Copy the SHA-256 of ${item.file_name}`" size="small" category="tertiary" />
          </template>
        </template>
        <template #cell(created_at)="{ item }"><time-ago :date="item.created_at" /></template>
        <template #cell(actions)="{ item }">
          <gl-button
            v-if="canDelete"
            size="small"
            icon="remove"
            variant="danger"
            category="secondary"
            :aria-label="`Delete ${item.file_name}`"
            title="Delete file"
            @click="removeFile(item)"
          />
        </template>
      </gl-table>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlClipboardButton, GlLoadingIcon, GlTable } from '@gitlab/ui';
import { api } from '../../api';
import CommandBlocks from '../../components/CommandBlocks.vue';
import PageHeader from '../../components/PageHeader.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { confirmAction } from '../../confirm';
import { packageFileUrl, packageInstructions, packageTypeName } from '../../packages';
import { session } from '../../session';
import { accessLevel, ACCESS, formatSize, projectApi, projectUrl } from '../../utils';

// /-/packages/:package_id: usage instructions for its type, and its files.
export default {
  name: 'ProjectPackage',
  components: { CommandBlocks, GlAlert, GlBadge, GlButton, GlClipboardButton, GlLoadingIcon, GlTable, PageHeader, TimeAgo },
  props: { project: { type: Object, required: true } },
  data: () => ({
    pkg: null, files: [], error: '',
    fields: [
      { key: 'file_name', label: 'Name' },
      { key: 'size', label: 'Size' },
      { key: 'sha256', label: 'SHA-256' },
      { key: 'created_at', label: 'Created' },
      { key: 'actions', label: '', tdClass: 'gl-text-right' },
    ],
  }),
  computed: {
    canDelete() {
      return accessLevel(this.project) >= ACCESS.MAINTAINER;
    },
    instructions() {
      const at = {
        origin: window.location.origin, projectId: this.project.id, rootNamespace: this.project.path_with_namespace.split('/')[0],
        username: session.user && session.user.username, fileName: this.files[0] && this.files[0].file_name,
      };
      return packageInstructions(this.pkg.package_type, at, this.pkg);
    },
  },
  watch: {
    '$route.params.package_id': { handler: 'load', immediate: true },
  },
  methods: {
    formatSize,
    packageTypeName,
    downloadUrl(file) {
      return packageFileUrl(this.project.id, this.pkg, file.file_name);
    },
    list() {
      this.$router.push(projectUrl(this.project, '/-/packages')).catch(() => {});
    },
    async load() {
      const base = projectApi(this.project, `/packages/${this.$route.params.package_id}`);
      this.error = '';
      try {
        const [pkg, files] = await Promise.all([api.get(base), api.all(`${base}/package_files`)]);
        this.pkg = pkg;
        this.files = files;
        document.title = `${pkg.name} ${pkg.version} · Package registry · gitrs`;
      } catch (e) {
        if (e.status === 404 && this.pkg) this.list(); // its last file was deleted, and the version with it
        else this.error = e.status === 404 ? 'Package not found.' : e.message;
      }
    },
    async remove() {
      const p = this.pkg;
      if (!(await confirmAction({ title: 'Delete package', body: `Delete ${p.name} ${p.version} and all its files? This cannot be undone.`, ok: 'Delete package' }))) return;
      try {
        await api.del(projectApi(this.project, `/packages/${p.id}`));
        this.list();
      } catch (e) {
        this.error = e.message;
      }
    },
    async removeFile(f) {
      const last = this.files.length === 1 && this.pkg.package_type !== 'generic';
      const body = `Delete ${f.file_name}?${last ? ' It is the only file: the version is deleted too.' : ''} This cannot be undone.`;
      if (!(await confirmAction({ title: 'Delete file', body, ok: 'Delete file' }))) return;
      try {
        await api.del(projectApi(this.project, `/packages/${this.pkg.id}/package_files/${f.id}`));
        await this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
