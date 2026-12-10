<template>
  <div ref="root" class="app-search" @keydown="onKey">
    <div class="app-search-box" :class="{ focused: open }">
      <gl-icon name="search" class="gl-shrink-0" variant="subtle" />
      <input
        ref="input"
        v-model="term"
        type="search"
        class="app-search-input"
        placeholder="Search or go to…"
        aria-label="Search or go to"
        role="combobox"
        aria-autocomplete="list"
        aria-controls="app-search-results"
        :aria-expanded="String(open)"
        :aria-activedescendant="active >= 0 ? `app-search-opt-${active}` : null"
        autocomplete="off"
        @focus="open = true"
        @input="onInput"
      />
      <kbd v-if="!open" class="app-search-kbd" aria-hidden="true">/</kbd>
    </div>
    <div v-if="open" id="app-search-results" class="app-search-panel" role="listbox">
      <gl-loading-icon v-if="loading" size="sm" class="gl-my-3" />
      <template v-for="group in groups">
        <div :key="`h-${group.title}`" class="app-search-group">{{ group.title }}</div>
        <a
          v-for="opt in group.options"
          :id="`app-search-opt-${opt.index}`"
          :key="`o-${opt.index}`"
          :href="$router.resolve(opt.to).href"
          role="option"
          :aria-selected="String(active === opt.index)"
          class="app-search-option"
          :class="{ active: active === opt.index }"
          @click.prevent="go(opt)"
          @mouseenter="active = opt.index"
        >
          <gl-icon :name="opt.icon" variant="subtle" class="gl-shrink-0" />
          <span class="gl-min-w-0 gl-grow gl-truncate">{{ opt.text }}</span>
          <span v-if="opt.hint" class="gl-shrink-0 gl-text-sm gl-text-subtle">{{ opt.hint }}</span>
        </a>
      </template>
      <div v-if="term.trim() && !loading && !options.length" class="gl-px-4 gl-py-3 gl-text-subtle">No results found.</div>
      <div v-if="term.trim()" class="app-search-footer">Press <kbd>Enter</kbd> to search everywhere for “{{ term.trim() }}”</div>
    </div>
  </div>
</template>

<script>
import { GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../api';
import { page } from '../page';
import { session } from '../session';
import { localPath, projectUrl } from '../utils';

// Top bar "Search or go to…": search in the current project, places, plus projects / issues /
// merge requests from GET /search.
export default {
  name: 'GlobalSearch',
  components: { GlIcon, GlLoadingIcon },
  data: () => ({ term: '', open: false, loading: false, results: { projects: [], issues: [], merge_requests: [] }, active: -1, timer: null, seq: 0 }),
  computed: {
    places() {
      const p = page.project;
      const list = [];
      if (p) {
        list.push({ text: `${p.name}: Issues`, icon: 'issues', to: projectUrl(p, '/-/issues') });
        list.push({ text: `${p.name}: Merge requests`, icon: 'merge-request', to: projectUrl(p, '/-/merge_requests') });
        list.push({ text: `${p.name}: Pipelines`, icon: 'pipeline', to: projectUrl(p, '/-/pipelines') });
      }
      if (session.user) {
        list.push({ text: 'Your projects', icon: 'project', to: '/dashboard/projects' });
        list.push({ text: 'To-Do List', icon: 'todo-done', to: '/dashboard/todos' });
        list.push({ text: 'Preferences', icon: 'preferences', to: '/-/user_settings/preferences' });
      }
      list.push({ text: 'Explore projects', icon: 'compass', to: '/explore/projects' });
      const t = this.term.trim().toLowerCase();
      return t ? list.filter((x) => x.text.toLowerCase().includes(t)) : list;
    },
    groups() {
      let index = 0;
      const mk = (title, items) => ({ title, options: items.map((o) => ({ ...o, index: index++ })) });
      const r = this.results;
      const p = page.project;
      const term = this.term.trim();
      return [
        mk('Search', p && term ? [{ text: `Search for “${term}” in ${p.name}`, icon: 'search', to: { path: '/search', query: { search: term, project_id: p.id, scope: 'blobs' } } }] : []),
        mk('Places', this.places),
        mk('Projects', r.projects.map((p) => ({ text: p.name_with_namespace || p.path_with_namespace, icon: 'project', to: `/${p.path_with_namespace}` }))),
        mk('Issues', r.issues.map((i) => ({ text: i.title, hint: i.references ? i.references.full : `#${i.iid}`, icon: 'issues', to: localPath(i.web_url) }))),
        mk('Merge requests', r.merge_requests.map((m) => ({ text: m.title, hint: m.references ? m.references.full : `!${m.iid}`, icon: 'merge-request', to: localPath(m.web_url) }))),
      ].filter((g) => g.options.length);
    },
    options() {
      return this.groups.flatMap((g) => g.options);
    },
  },
  watch: {
    $route() {
      this.close();
    },
  },
  mounted() {
    document.addEventListener('mousedown', this.outside);
  },
  beforeDestroy() {
    document.removeEventListener('mousedown', this.outside);
    clearTimeout(this.timer);
  },
  methods: {
    go(opt) {
      this.$router.push(opt.to).catch(() => {});
      this.term = '';
      this.results = { projects: [], issues: [], merge_requests: [] };
      this.close();
    },
    focus() {
      this.$refs.input.focus();
    },
    close() {
      this.open = false;
      this.active = -1;
      this.$refs.input?.blur();
    },
    outside(e) {
      if (this.open && !this.$refs.root.contains(e.target)) this.open = false;
    },
    onInput() {
      this.open = true;
      this.active = -1;
      clearTimeout(this.timer);
      this.timer = setTimeout(this.search, 250);
    },
    async search() {
      const term = this.term.trim();
      const seq = ++this.seq;
      if (term.length < 2) {
        this.results = { projects: [], issues: [], merge_requests: [] };
        this.loading = false;
        return;
      }
      this.loading = true;
      const get = (scope) => api.get('/search', { scope, search: term, per_page: 5 }).catch(() => []);
      const [projects, issues, mrs] = await Promise.all([get('projects'), get('issues'), get('merge_requests')]);
      if (seq !== this.seq) return; // a newer query is running
      this.results = { projects, issues, merge_requests: mrs };
      this.loading = false;
    },
    onKey(e) {
      const n = this.options.length;
      if (e.key === 'Escape') this.close();
      else if (e.key === 'ArrowDown' && n) {
        e.preventDefault();
        this.active = (this.active + 1) % n;
      } else if (e.key === 'ArrowUp' && n) {
        e.preventDefault();
        this.active = (this.active - 1 + n) % n;
      } else if (e.key === 'Enter') {
        e.preventDefault();
        const opt = this.options[this.active];
        const term = this.term.trim();
        if (opt) this.go(opt);
        else if (term) {
          this.$router.push({ path: '/search', query: { search: term, scope: 'projects' } }).catch(() => {});
          this.close();
        }
      }
    },
  },
};
</script>
