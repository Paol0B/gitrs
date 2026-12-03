<template>
  <div>
    <div class="gl-mb-5 gl-flex gl-items-center gl-gap-3">
      <gl-avatar :size="48" :src="avatarSrc(project.avatar_url)" :entity-name="project.name" :entity-id="project.id" shape="rect" />
      <h1 class="gl-m-0 gl-min-w-0 gl-grow gl-truncate gl-text-size-h1">
        {{ project.name }}
        <gl-icon :name="visibility.icon" :aria-label="visibility.text" :title="visibility.text" variant="subtle" class="gl-ml-1 gl-align-middle" />
      </h1>
      <gl-disclosure-dropdown :items="actions" icon="ellipsis_v" toggle-text="Project actions" text-sr-only category="tertiary" no-caret placement="bottom-end" />
    </div>

    <div class="overview-grid">
      <div class="gl-min-w-0">
        <template v-if="project.empty_repo || !project.default_branch">
          <h2 class="gl-heading-2">The repository for this project is empty</h2>
          <div v-if="canWrite" class="gl-mb-5 gl-flex gl-flex-wrap gl-gap-3">
            <gl-button variant="confirm" icon="doc-new" :to="url(`/-/new/${encodeURIComponent(branch)}/`)">New file</gl-button>
            <gl-button icon="upload" @click="uploadOpen = true">Upload file</gl-button>
            <repo-action-modal v-model="uploadOpen" mode="upload" :project="project" :ref-name="branch" empty />
          </div>
          <p>
            Push with a personal access token as the password (create one in
            <router-link to="/-/user_settings/personal_access_tokens">Access tokens</router-link>).
          </p>
          <label for="clone-url" class="gl-mb-1 gl-block gl-font-bold">Clone with HTTPS</label>
          <gl-form-input-group id="clone-url" :value="clone" readonly select-on-click class="gl-mb-5 gl-max-w-48">
            <template #append><gl-clipboard-button :text="clone" title="Copy URL" /></template>
          </gl-form-input-group>
          <h3 class="gl-heading-4">Create a new repository</h3>
          <pre class="gl-whitespace-pre-wrap">{{ newRepo }}</pre>
          <h3 class="gl-heading-4">Push an existing folder</h3>
          <pre class="gl-whitespace-pre-wrap">{{ existingFolder }}</pre>
          <h3 class="gl-heading-4">Push an existing Git repository</h3>
          <pre class="gl-whitespace-pre-wrap">{{ existingRepo }}</pre>
        </template>
        <tree-browser v-else :project="project" :ref-name="project.default_branch" path="" @entries="entries = $event" />
      </div>

      <aside class="gl-min-w-0" aria-label="Project information">
        <h2 class="gl-heading-4 gl-mb-3">Project information</h2>
        <p v-if="project.description" class="gl-mb-4">{{ project.description }}</p>
        <language-bar :languages="languages" />
        <ul class="gl-m-0 gl-flex gl-list-none gl-flex-col gl-gap-3 gl-p-0">
          <li v-if="commitCount !== null && !project.empty_repo">
            <router-link :to="commitsUrl" class="info-link"><gl-icon name="commit" /> <strong>{{ commitCount }}</strong> {{ commitCount === 1 ? 'Commit' : 'Commits' }}</router-link>
          </li>
          <li v-if="branchCount !== null">
            <router-link :to="url('/-/branches')" class="info-link"><gl-icon name="branch" /> <strong>{{ branchCount }}</strong> {{ branchCount === 1 ? 'Branch' : 'Branches' }}</router-link>
          </li>
          <li v-if="tagCount !== null">
            <router-link :to="url('/-/tags')" class="info-link"><gl-icon name="tag" /> <strong>{{ tagCount }}</strong> {{ tagCount === 1 ? 'Tag' : 'Tags' }}</router-link>
          </li>
          <li v-for="doc in docs" :key="doc.path">
            <router-link :to="blobUrl(doc.path)" class="info-link"><gl-icon :name="doc.icon" /> {{ doc.label }}</router-link>
          </li>
          <li class="gl-flex gl-items-center gl-gap-2 gl-text-subtle">
            <gl-icon name="calendar" /> Created on {{ formatDay(project.created_at) }}
          </li>
        </ul>
      </aside>
    </div>
  </div>
</template>

<script>
import { GlAvatar, GlButton, GlClipboardButton, GlDisclosureDropdown, GlFormInputGroup, GlIcon } from '@gitlab/ui';
import { api } from '../../api';
import LanguageBar from '../../components/LanguageBar.vue';
import RepoActionModal from '../../components/RepoActionModal.vue';
import TreeBrowser from '../../components/TreeBrowser.vue';
import { accessLevel, ACCESS, avatarSrc, cloneUrl, formatDay, projectApi, projectUrl, refUrl } from '../../utils';

const DOCS = [
  { re: /^readme(\.|$)/i, label: 'README', icon: 'doc-text' },
  { re: /^contributing(\.|$)/i, label: 'CONTRIBUTING', icon: 'doc-text' },
  { re: /^(licen[cs]e|copying)(\.|$)/i, label: 'LICENSE', icon: 'license' },
];

export default {
  name: 'ProjectOverview',
  components: { GlAvatar, GlButton, GlClipboardButton, GlDisclosureDropdown, GlFormInputGroup, GlIcon, LanguageBar, RepoActionModal, TreeBrowser },
  props: { project: { type: Object, required: true } },
  data: () => ({ entries: [], commitCount: null, branchCount: null, tagCount: null, languages: {}, uploadOpen: false }),
  computed: {
    canWrite() {
      return accessLevel(this.project) >= ACCESS.DEVELOPER;
    },
    clone() {
      return cloneUrl(this.project);
    },
    visibility() {
      return {
        public: { icon: 'earth', text: 'Public - The project can be accessed without any authentication.' },
        internal: { icon: 'shield', text: 'Internal - The project can be accessed by any signed-in user.' },
        private: { icon: 'lock', text: 'Private - Project access must be granted explicitly to each user.' },
      }[this.project.visibility] || { icon: 'lock', text: this.project.visibility };
    },
    actions() {
      const items = [{ text: `Copy project ID: ${this.project.id}`, action: () => navigator.clipboard.writeText(String(this.project.id)) }];
      if (accessLevel(this.project) >= ACCESS.MAINTAINER) items.push({ text: 'Settings', to: this.url('/-/settings/general') });
      return items;
    },
    commitsUrl() {
      return refUrl(this.project, 'commits', this.project.default_branch);
    },
    docs() {
      return DOCS.map((d) => {
        const e = this.entries.find((x) => x.type === 'blob' && d.re.test(x.name));
        return e && { ...d, path: e.path };
      }).filter(Boolean);
    },
    branch() {
      return this.project.default_branch || 'main';
    },
    newRepo() {
      return [
        `git clone ${this.clone}`,
        `cd ${this.project.path}`,
        `git switch --create ${this.branch}`,
        'touch README.md',
        'git add README.md',
        'git commit -m "Add README"',
        `git push --set-upstream origin ${this.branch}`,
      ].join('\n');
    },
    existingFolder() {
      return [
        'cd existing_folder',
        `git init --initial-branch=${this.branch}`,
        `git remote add origin ${this.clone}`,
        'git add .',
        'git commit -m "Initial commit"',
        `git push --set-upstream origin ${this.branch}`,
      ].join('\n');
    },
    existingRepo() {
      return ['cd existing_repo', 'git remote rename origin old-origin', `git remote add origin ${this.clone}`, 'git push --set-upstream origin --all', 'git push --set-upstream origin --tags'].join('\n');
    },
  },
  created() {
    this.loadCounts();
  },
  methods: {
    avatarSrc,
    formatDay,
    url(s) {
      return projectUrl(this.project, s);
    },
    blobUrl(path) {
      return refUrl(this.project, 'blob', this.project.default_branch, path);
    },
    // Counts for "Project information": statistics.commit_count and the branch/tag list totals.
    async loadCounts() {
      const total = (path) => api.page(projectApi(this.project, path), { per_page: 1 }).then((r) => r.total).catch(() => null);
      const [stats, branches, tags, languages] = await Promise.all([
        api.get(projectApi(this.project), { statistics: true }).catch(() => null),
        total('/repository/branches'),
        total('/repository/tags'),
        api.get(projectApi(this.project, '/languages')).catch(() => ({})),
      ]);
      this.languages = languages || {};
      this.commitCount = stats && stats.statistics ? stats.statistics.commit_count : null;
      this.branchCount = branches;
      this.tagCount = tags;
    },
  },
};
</script>
