<template>
  <div>
    <div class="gl-flex gl-items-center gl-gap-3" :class="project.forked_from_project ? 'gl-mb-2' : 'gl-mb-5'">
      <gl-avatar :size="48" :src="avatarSrc(project.avatar_url)" :entity-name="project.name" :entity-id="project.id" shape="rect" />
      <h1 class="gl-m-0 gl-min-w-0 gl-grow gl-truncate gl-text-size-h1">
        {{ project.name }}
        <gl-icon :name="visibility.icon" :aria-label="visibility.text" :title="visibility.text" variant="subtle" class="gl-ml-1 gl-align-middle" />
      </h1>
      <gl-button v-if="canFork" icon="fork" title="Create a fork of this project" @click="openFork">
        Fork <gl-badge variant="neutral" class="gl-ml-1" :aria-label="`${project.forks_count || 0} forks`">{{ project.forks_count || 0 }}</gl-badge>
      </gl-button>
      <gl-disclosure-dropdown :items="actions" icon="ellipsis_v" toggle-text="Project actions" text-sr-only category="tertiary" no-caret placement="bottom-end" />
    </div>
    <p v-if="project.forked_from_project" class="gl-mb-5 gl-text-subtle">
      Forked from
      <router-link :to="`/${project.forked_from_project.path_with_namespace}`">{{ project.forked_from_project.name_with_namespace || project.forked_from_project.path_with_namespace }}</router-link>
    </p>

    <div class="overview-grid">
      <div class="gl-min-w-0">
        <div v-if="importing" class="gl-flex gl-items-center gl-gap-3 gl-py-6">
          <gl-loading-icon size="md" />
          <span class="gl-text-size-h2 gl-font-bold">Forking in progress</span>
          <span class="gl-text-subtle">The repository is being copied; this page updates when it is ready.</span>
        </div>
        <gl-alert v-else-if="project.import_status === 'failed'" variant="danger" :dismissible="false">
          Forking failed<template v-if="project.import_error">: {{ project.import_error }}</template>. Delete this project and fork again.
        </gl-alert>
        <template v-else-if="project.empty_repo || !project.default_branch">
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

    <gl-modal
      v-if="canFork"
      v-model="forkOpen"
      modal-id="fork-project"
      title="Fork project"
      :action-primary="{ text: 'Fork project', attributes: { variant: 'confirm', loading: forking, disabled: !fork.path.trim() } }"
      :action-cancel="{ text: 'Cancel' }"
      @primary.prevent="createFork"
    >
      <p class="gl-text-subtle">A fork is a copy of the project in your namespace or one of your groups; merge requests from it can target this project.</p>
      <gl-alert v-if="forkError" variant="danger" :dismissible="false" class="gl-mb-4">{{ forkError }}</gl-alert>
      <gl-form-group label="Project name" label-for="fork-name">
        <gl-form-input id="fork-name" v-model="fork.name" />
      </gl-form-group>
      <gl-form-group label="Namespace" label-for="fork-ns">
        <namespace-select v-if="forkOpen" id="fork-ns" v-model="fork.namespace_id" @selected="forkNs = $event" />
      </gl-form-group>
      <gl-form-group label="Project URL" label-for="fork-path">
        <gl-form-input-group id="fork-path" v-model="fork.path">
          <template #prepend><gl-input-group-text>{{ session.externalUrl }}/{{ forkNs ? forkNs.full_path : session.user.username }}/</gl-input-group-text></template>
        </gl-form-input-group>
      </gl-form-group>
      <gl-form-group label="Visibility level" description="A fork cannot be more visible than the original project.">
        <gl-form-radio-group v-model="fork.visibility" :options="forkVisibilities" />
      </gl-form-group>
    </gl-modal>
  </div>
</template>

<script>
import {
  GlAlert, GlAvatar, GlBadge, GlButton, GlClipboardButton, GlDisclosureDropdown, GlFormGroup, GlFormInput, GlFormInputGroup, GlFormRadioGroup, GlIcon,
  GlInputGroupText, GlLoadingIcon, GlModal,
} from '@gitlab/ui';
import { api } from '../../api';
import LanguageBar from '../../components/LanguageBar.vue';
import NamespaceSelect from '../../components/NamespaceSelect.vue';
import RepoActionModal from '../../components/RepoActionModal.vue';
import TreeBrowser from '../../components/TreeBrowser.vue';
import { session } from '../../session';
import { accessLevel, ACCESS, avatarSrc, cloneUrl, compact, formatDay, projectApi, projectUrl, refUrl } from '../../utils';

const VISIBILITIES = [
  { value: 'private', text: 'Private: only project members can see it' },
  { value: 'internal', text: 'Internal: any signed-in user can see it' },
  { value: 'public', text: 'Public: anyone can see it, without signing in' },
];

const DOCS = [
  { re: /^readme(\.|$)/i, label: 'README', icon: 'doc-text' },
  { re: /^contributing(\.|$)/i, label: 'CONTRIBUTING', icon: 'doc-text' },
  { re: /^(licen[cs]e|copying)(\.|$)/i, label: 'LICENSE', icon: 'license' },
];

export default {
  name: 'ProjectOverview',
  components: {
    GlAlert, GlAvatar, GlBadge, GlButton, GlClipboardButton, GlDisclosureDropdown, GlFormGroup, GlFormInput, GlFormInputGroup, GlFormRadioGroup, GlIcon,
    GlInputGroupText, GlLoadingIcon, GlModal, LanguageBar, NamespaceSelect, RepoActionModal, TreeBrowser,
  },
  props: { project: { type: Object, required: true } },
  data: () => ({
    session, entries: [], commitCount: null, branchCount: null, tagCount: null, languages: {}, uploadOpen: false,
    forkOpen: false, forking: false, forkError: '', fork: { name: '', path: '', visibility: '', namespace_id: null }, forkNs: null, timer: null,
  }),
  computed: {
    // As the API: a signed-in user who can read the code.
    canFork() {
      return Boolean(session.user) && (accessLevel(this.project) >= ACCESS.REPORTER || this.project.visibility !== 'private');
    },
    importing() {
      return ['scheduled', 'started'].includes(this.project.import_status);
    },
    // Up to the project's own visibility.
    forkVisibilities() {
      const max = VISIBILITIES.findIndex((v) => v.value === this.project.visibility);
      return VISIBILITIES.slice(0, max + 1);
    },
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
    // For the shell commands below: a branch name may hold characters the shell acts on.
    shellBranch() {
      return /^[\w./-]+$/.test(this.branch) ? this.branch : `'${this.branch.replace(/'/g, "'\\''")}'`;
    },
    newRepo() {
      return [
        `git clone ${this.clone}`,
        `cd ${this.project.path}`,
        `git switch --create ${this.shellBranch}`,
        'touch README.md',
        'git add README.md',
        'git commit -m "Add README"',
        `git push --set-upstream origin ${this.shellBranch}`,
      ].join('\n');
    },
    existingFolder() {
      return [
        'cd existing_folder',
        `git init --initial-branch=${this.shellBranch}`,
        `git remote add origin ${this.clone}`,
        'git add .',
        'git commit -m "Initial commit"',
        `git push --set-upstream origin ${this.shellBranch}`,
      ].join('\n');
    },
    existingRepo() {
      return ['cd existing_repo', 'git remote rename origin old-origin', `git remote add origin ${this.clone}`, 'git push --set-upstream origin --all', 'git push --set-upstream origin --tags'].join('\n');
    },
  },
  watch: {
    importing: {
      immediate: true,
      handler(v) {
        clearTimeout(this.timer);
        if (v) this.timer = setTimeout(this.pollImport, 2000);
      },
    },
  },
  created() {
    this.loadCounts();
  },
  beforeDestroy() {
    clearTimeout(this.timer);
  },
  methods: {
    async pollImport() {
      try {
        const p = await api.get(projectApi(this.project));
        if (!['scheduled', 'started'].includes(p.import_status)) {
          this.$emit('project-updated', p);
          this.loadCounts();
          return;
        }
      } catch {
        // retried below
      }
      this.timer = setTimeout(this.pollImport, 2000);
    },
    openFork() {
      this.fork = { name: this.project.name, path: this.project.path, visibility: this.project.visibility, namespace_id: this.fork.namespace_id };
      this.forkError = '';
      this.forkOpen = true;
    },
    async createFork() {
      this.forking = true;
      this.forkError = '';
      try {
        const p = await api.post(projectApi(this.project, '/fork'), compact({ name: this.fork.name.trim(), path: this.fork.path.trim(), visibility: this.fork.visibility, namespace_id: this.fork.namespace_id }));
        this.forkOpen = false;
        this.$router.push(`/${p.path_with_namespace}`).catch(() => {});
      } catch (e) {
        this.forkError = e.message;
      } finally {
        this.forking = false;
      }
    },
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
