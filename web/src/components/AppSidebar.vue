<template>
  <nav ref="nav" class="app-sidebar" :class="{ collapsed: mini, open: page.sidebarOpen }" aria-label="Main navigation">
    <div class="sb-scroll">
      <div class="sb-context">
        <div v-if="!mini" class="sb-label">{{ ctx.label }}</div>
        <router-link v-if="ctx.header" :to="ctx.header.to" class="sb-item sb-header" :title="ctx.header.text">
          <gl-avatar :size="24" shape="rect" :src="ctx.header.src" :entity-name="ctx.header.text" :entity-id="ctx.header.entityId" />
          <span v-if="!mini" class="gl-truncate">{{ ctx.header.text }}</span>
        </router-link>
      </div>

      <gl-loading-icon v-if="ctx.loading" size="sm" class="gl-my-4" />

      <ul v-if="ctx.items" class="sb-list">
        <li v-for="item in ctx.items" :key="item.id">
          <router-link :to="item.to" class="sb-item" :class="{ active: item.id === activeId }" :title="mini ? item.text : null">
            <gl-icon :name="item.icon" />
            <span v-if="!mini" class="gl-grow gl-truncate">{{ item.text }}</span>
            <span v-if="!mini && item.counter && counts[item.counter]" class="app-top-count">{{ counts[item.counter] }}</span>
          </router-link>
        </li>
      </ul>

      <template v-if="ctx.groups">
        <section class="sb-section">
          <button
            type="button"
            class="sb-item sb-group"
            :class="{ 'has-active': pinnedActive }"
            :aria-expanded="String(isOpen(pinnedGroup) && !mini)"
            :title="mini ? 'Pinned' : null"
            @click="mini ? null : toggle(pinnedGroup)"
            @mouseenter="hover($event, pinnedGroup)"
            @mouseleave="leave"
          >
            <gl-icon name="thumbtack" />
            <template v-if="!mini">
              <span class="gl-grow">Pinned</span>
              <gl-icon :name="isOpen(pinnedGroup) ? 'chevron-down' : 'chevron-right'" :size="16" class="sb-chevron" />
            </template>
          </button>
          <ul v-if="isOpen(pinnedGroup) && !mini" class="sb-list">
            <li v-for="item in pinned" :key="item.id" class="sb-row">
              <router-link :to="item.to" class="sb-item sb-sub" :class="{ active: item.id === activeId }">
                <span class="gl-grow gl-truncate">{{ item.pinText || item.text }}</span>
              </router-link>
              <button type="button" class="sb-pin" :aria-label="`Unpin ${item.pinText || item.text}`" title="Unpin item" @click="togglePin(item)">
                <gl-icon name="thumbtack-solid" :size="12" />
              </button>
            </li>
            <li v-if="!pinned.length" class="sb-empty">Pin frequently used pages here.</li>
          </ul>
        </section>
        <hr class="sb-sep" />
        <section v-for="g in ctx.groups" :key="g.id" class="sb-section">
          <button
            type="button"
            class="sb-item sb-group"
            :class="{ 'has-active': groupActive(g) }"
            :aria-expanded="String(isOpen(g) && !mini)"
            :title="mini ? g.text : null"
            @click="clickGroup(g)"
            @mouseenter="hover($event, g)"
            @mouseleave="leave"
          >
            <gl-icon :name="g.icon" />
            <template v-if="!mini">
              <span class="gl-grow">{{ g.text }}</span>
              <gl-icon :name="isOpen(g) ? 'chevron-down' : 'chevron-right'" :size="16" class="sb-chevron" />
            </template>
          </button>
          <ul v-if="isOpen(g) && !mini" class="sb-list">
            <li v-for="item in g.items" :key="item.id" class="sb-row">
              <router-link :to="item.to" class="sb-item sb-sub" :class="{ active: item.id === activeId && !pinnedActive }">
                <span class="gl-grow gl-truncate">{{ item.text }}</span>
              </router-link>
              <button
                type="button"
                class="sb-pin"
                :aria-label="`${pins.includes(item.id) ? 'Unpin' : 'Pin'} ${item.text}`"
                :title="pins.includes(item.id) ? 'Unpin item' : 'Pin item'"
                @click="togglePin(item)"
              >
                <gl-icon :name="pins.includes(item.id) ? 'thumbtack-solid' : 'thumbtack'" :size="12" />
              </button>
            </li>
          </ul>
        </section>
      </template>
    </div>

    <div class="sb-footer">
      <button type="button" class="sb-item" :title="mini ? 'Help' : null" @click="page.help = true">
        <gl-icon name="question-o" />
        <span v-if="!mini">Help</span>
      </button>
      <button type="button" class="sb-item sb-collapse" :title="mini ? 'Expand sidebar' : null" @click="toggleCollapsed">
        <gl-icon :name="mini ? 'expand-right' : 'collapse-left'" />
        <span v-if="!mini">Collapse sidebar</span>
      </button>
    </div>

    <div
      v-if="flyout"
      class="sb-flyout"
      :style="{ top: `${flyout.top}px`, left: `${flyout.left}px` }"
      @mouseenter="cancelClose"
      @mouseleave="leave"
    >
      <div class="sb-flyout-title">{{ flyout.text }}</div>
      <router-link v-for="item in flyout.items" :key="item.id" :to="item.to" class="sb-item" :class="{ active: item.id === activeId }">
        {{ item.pinText || item.text }}
      </router-link>
      <div v-if="!flyout.items.length" class="sb-empty">Nothing pinned yet.</div>
    </div>
  </nav>
</template>

<script>
import { GlAvatar, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { DEFAULT_PINS } from '../nav';
import { page } from '../page';
import { counts } from '../session';

const PINS_KEY = 'gitrs:sidebar:pins';
const COLLAPSED_KEY = 'gitrs:sidebar:collapsed';
const SECTIONS_KEY = 'gitrs:sidebar:sections';
const narrowQuery = window.matchMedia('(max-width: 767px)');
const read = (key, fallback) => {
  try {
    const v = JSON.parse(localStorage.getItem(key));
    return v === null ? fallback : v;
  } catch {
    return fallback;
  }
};
const write = (key, v) => {
  try {
    localStorage.setItem(key, JSON.stringify(v));
  } catch {
    // per-browser convenience only
  }
};

// Left navigation like GitLab's super sidebar: context header, pinned items (project), sections
// that open only for the current page unless the user toggled them (remembered), hover flyouts for
// closed sections, help and collapse buttons. `ctx` comes from navContext() in nav.js.
export default {
  name: 'AppSidebar',
  components: { GlAvatar, GlIcon, GlLoadingIcon },
  props: { ctx: { type: Object, required: true } },
  data: () => ({
    page,
    counts,
    collapsed: read(COLLAPSED_KEY, false),
    narrow: narrowQuery.matches,
    pins: read(PINS_KEY, DEFAULT_PINS),
    sections: read(SECTIONS_KEY, {}),
    flyout: null,
    closeTimer: null,
  }),
  computed: {
    // Icon-only mode is a desktop preference; the phone drawer always shows labels.
    mini() {
      return this.collapsed && !this.narrow;
    },
    allItems() {
      return this.ctx.items || (this.ctx.groups || []).flatMap((g) => g.items);
    },
    pinned() {
      return this.pins.map((id) => this.allItems.find((i) => i.id === id)).filter(Boolean);
    },
    pinnedGroup() {
      return { id: 'pinned', text: 'Pinned', items: this.pinned };
    },
    // The one entry for the current page; a pinned page is highlighted in Pinned only.
    activeId() {
      const item = this.allItems.find((i) => this.matches(i));
      return item ? item.id : null;
    },
    pinnedActive() {
      return Boolean(this.activeId) && this.pins.includes(this.activeId);
    },
  },
  watch: {
    '$route.path'() {
      this.flyout = null;
      page.sidebarOpen = false;
    },
  },
  mounted() {
    narrowQuery.addEventListener('change', this.onNarrow);
  },
  beforeDestroy() {
    clearTimeout(this.closeTimer);
    narrowQuery.removeEventListener('change', this.onNarrow);
  },
  methods: {
    onNarrow(e) {
      this.narrow = e.matches;
    },
    matches(item) {
      const path = this.$route.path;
      if (!item.match) return path === item.to;
      const rest = path.slice((this.ctx.base || '').length);
      return item.match.some((m) => (m.endsWith('$') ? rest === m.slice(0, -1) : rest.startsWith(m)));
    },
    groupActive(g) {
      return !this.pinnedActive && g.items.some((i) => i.id === this.activeId);
    },
    // Remembered toggle, else open only the section of the current page (and Pinned).
    isOpen(g) {
      if (this.sections[g.id] !== undefined) return this.sections[g.id];
      return g.id === 'pinned' || this.groupActive(g);
    },
    toggle(g) {
      this.sections = { ...this.sections, [g.id]: !this.isOpen(g) };
      write(SECTIONS_KEY, this.sections);
      this.flyout = null;
    },
    clickGroup(g) {
      if (this.mini) {
        this.$router.push(g.items[0].to).catch(() => {});
        return;
      }
      this.toggle(g);
    },
    togglePin(item) {
      this.pins = this.pins.includes(item.id) ? this.pins.filter((id) => id !== item.id) : [...this.pins, item.id];
      write(PINS_KEY, this.pins);
    },
    toggleCollapsed() {
      this.collapsed = !this.collapsed;
      this.flyout = null;
      write(COLLAPSED_KEY, this.collapsed);
    },
    // Flyout next to a closed section (every section when the sidebar is collapsed).
    hover(e, group) {
      if (this.narrow || (this.isOpen(group) && !this.mini)) return;
      this.cancelClose();
      const rect = e.currentTarget.getBoundingClientRect();
      const nav = this.$refs.nav.getBoundingClientRect();
      this.flyout = { id: group.id, text: group.text, items: group.items, top: rect.top, left: nav.right + 4 };
    },
    leave() {
      this.cancelClose();
      this.closeTimer = setTimeout(() => {
        this.flyout = null;
      }, 200);
    },
    cancelClose() {
      clearTimeout(this.closeTimer);
    },
  },
};
</script>
