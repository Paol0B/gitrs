<template>
  <div ref="root">
    <button type="button" class="sb-item sb-header ctx-toggle" :title="`${header.text}: switch project (p)`" aria-haspopup="listbox" :aria-expanded="String(open)" @click="open ? close() : show()">
      <gl-avatar :size="24" shape="rect" :src="header.src" :entity-name="header.text" :entity-id="header.entityId" />
      <span class="sb-text gl-grow gl-truncate">{{ header.text }}</span>
      <gl-icon name="chevron-down" :size="12" class="sb-text gl-shrink-0" />
    </button>
    <div v-if="open" class="ctx-panel" :style="pos" @keydown="onKey">
      <div class="app-search-box focused">
        <gl-icon name="search" class="gl-shrink-0" variant="subtle" />
        <input
          ref="input"
          v-model="term"
          type="search"
          class="app-search-input"
          placeholder="Jump to a project…"
          aria-label="Jump to a project"
          role="combobox"
          aria-autocomplete="list"
          aria-controls="ctx-options"
          aria-expanded="true"
          :aria-activedescendant="`ctx-opt-${active}`"
          autocomplete="off"
          @input="onInput"
        />
      </div>
      <div id="ctx-options" class="ctx-list" role="listbox">
        <a
          v-for="(o, i) in options"
          :id="`ctx-opt-${i}`"
          :key="o.key"
          :href="$router.resolve(o.to).href"
          role="option"
          :aria-selected="String(active === i)"
          class="app-search-option"
          :class="{ active: active === i }"
          @click.prevent="go(o)"
          @mouseenter="active = i"
        >
          <gl-icon v-if="o.icon" :name="o.icon" variant="subtle" class="gl-shrink-0" />
          <gl-avatar v-else :size="24" shape="rect" :src="o.src" :entity-name="o.text" :entity-id="o.entityId" />
          <span class="gl-min-w-0 gl-grow">
            <span class="gl-block gl-truncate">{{ o.text }}</span>
            <span v-if="o.hint" class="gl-block gl-truncate gl-text-sm gl-text-subtle">{{ o.hint }}</span>
          </span>
        </a>
        <gl-loading-icon v-if="loading" size="sm" class="gl-my-3" />
        <div v-else-if="!projects.length" class="gl-px-4 gl-py-3 gl-text-subtle">No projects found.</div>
      </div>
      <div class="app-search-footer"><kbd>↑</kbd> <kbd>↓</kbd> to move · <kbd>Enter</kbd> to open · <kbd>Esc</kbd> to close</div>
    </div>
  </div>
</template>

<script>
import { GlAvatar, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../api';
import { session } from '../session';
import { avatarSrc, projectUrl, typing } from '../utils';

// The sidebar's context header as a project switcher: the most recently active projects, a search
// over all of them, arrow keys, and `p` to open it from anywhere on the page.
export default {
  name: 'ContextSwitcher',
  components: { GlAvatar, GlIcon, GlLoadingIcon },
  props: { header: { type: Object, required: true } },
  data: () => ({ open: false, term: '', projects: [], loading: false, active: 0, pos: {}, seq: 0, timer: null }),
  computed: {
    options() {
      // Without a search the current project is the first entry; a search lists it like the others.
      const term = this.term.trim();
      const list = term ? [] : [{ key: 'home', text: this.header.text, hint: 'Overview', to: this.header.to, src: this.header.src, entityId: this.header.entityId }];
      for (const p of this.projects) {
        const to = projectUrl(p);
        if (term || to !== this.header.to) list.push({ key: `p${p.id}`, text: p.name, hint: p.path_with_namespace, to, src: avatarSrc(p.avatar_url), entityId: p.id });
      }
      list.push({ key: 'all', icon: 'project', text: 'View all projects', to: session.user ? '/dashboard/projects' : '/explore' });
      return list;
    },
  },
  watch: {
    '$route.path': 'close',
  },
  mounted() {
    document.addEventListener('keydown', this.shortcut);
    document.addEventListener('mousedown', this.outside);
  },
  beforeDestroy() {
    document.removeEventListener('keydown', this.shortcut);
    document.removeEventListener('mousedown', this.outside);
    clearTimeout(this.timer);
  },
  methods: {
    show() {
      // Fixed, below the header: the sidebar clips what overflows it, and may be collapsed or off screen.
      const r = this.$refs.root.getBoundingClientRect();
      const top = r.bottom > 0 ? r.bottom + 4 : 56;
      this.pos = { left: `${Math.max(8, r.left)}px`, top: `${top}px`, maxHeight: `calc(100vh - ${top}px - 0.5rem)` };
      this.open = true;
      this.term = '';
      this.active = 0;
      this.search();
      this.$nextTick(() => this.$refs.input.focus());
    },
    close() {
      this.open = false;
    },
    outside(e) {
      if (this.open && !this.$refs.root.contains(e.target)) this.close();
    },
    shortcut(e) {
      if (e.key !== 'p' || e.ctrlKey || e.metaKey || e.altKey || typing(e.target) || document.querySelector('.modal.show')) return;
      e.preventDefault();
      this.show();
    },
    onInput() {
      clearTimeout(this.timer);
      this.timer = setTimeout(this.search, 200);
    },
    async search() {
      const seq = ++this.seq;
      const term = this.term.trim();
      this.loading = true;
      const query = { order_by: 'last_activity_at', per_page: 12, ...(term ? { search: term } : session.user ? { membership: true } : {}) };
      const projects = await api.get('/projects', query).catch(() => []);
      if (seq !== this.seq) return; // a newer query is running
      this.projects = projects;
      this.active = term && projects.length ? 0 : Math.min(this.active, this.options.length - 1);
      this.loading = false;
    },
    go(o) {
      this.close();
      this.$router.push(o.to).catch(() => {});
    },
    onKey(e) {
      const n = this.options.length;
      if (e.key === 'Escape') this.close();
      else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        this.active = (this.active + (e.key === 'ArrowDown' ? 1 : n - 1)) % n;
        this.$nextTick(() => document.getElementById(`ctx-opt-${this.active}`)?.scrollIntoView({ block: 'nearest' }));
      } else if (e.key === 'Enter') {
        e.preventDefault();
        this.go(this.options[this.active]);
      }
    },
  },
};
</script>
