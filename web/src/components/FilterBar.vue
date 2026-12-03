<template>
  <div class="filter-bar" role="search">
    <gl-disclosure-dropdown
      v-if="storageKey"
      :items="recentItems"
      icon="history"
      toggle-text="Recent searches"
      text-sr-only
      no-caret
      category="tertiary"
      class="filter-bar-recent"
    />
    <form class="filter-bar-search" @submit.prevent="submit">
      <input
        v-model="term"
        type="search"
        class="filter-bar-input"
        :placeholder="placeholder"
        :aria-label="placeholder"
        autocomplete="off"
      />
      <button type="submit" class="filter-bar-go" aria-label="Search" title="Search">
        <gl-icon name="search" />
      </button>
    </form>
    <div v-if="$slots.default" class="filter-bar-filters"><slot /></div>
    <div v-if="sortOptions.length" class="filter-bar-sort">
      <gl-collapsible-listbox
        :items="sortOptions"
        :selected="sort"
        :toggle-text="sortLabel"
        header-text="Sort by"
        placement="bottom-end"
        @select="$emit('sort', { sort: $event, direction })"
      />
      <gl-button
        :icon="direction === 'asc' ? 'sort-lowest' : 'sort-highest'"
        :aria-label="direction === 'asc' ? 'Sorting ascending' : 'Sorting descending'"
        :title="direction === 'asc' ? 'Sort direction: ascending' : 'Sort direction: descending'"
        @click="$emit('sort', { sort, direction: direction === 'asc' ? 'desc' : 'asc' })"
      />
    </div>
  </div>
</template>

<script>
import { GlButton, GlCollapsibleListbox, GlDisclosureDropdown, GlIcon } from '@gitlab/ui';

const MAX_RECENT = 5;
const load = (key) => {
  try {
    return JSON.parse(localStorage.getItem(`gitrs:recent:${key}`)) || [];
  } catch {
    return [];
  }
};

// GitLab-style filter band: recent searches, a search box applied on Enter, optional filter
// controls (default slot) and a sort field with a direction toggle. Emits "search" and "sort".
export default {
  name: 'FilterBar',
  components: { GlButton, GlCollapsibleListbox, GlDisclosureDropdown, GlIcon },
  props: {
    value: { type: String, default: '' },
    placeholder: { type: String, default: 'Search or filter results…' },
    // Remembers the last searches in this browser under this key.
    storageKey: { type: String, default: '' },
    sortOptions: { type: Array, default: () => [] },
    sort: { type: String, default: '' },
    direction: { type: String, default: 'desc' },
  },
  data() {
    return { term: this.value, recent: this.storageKey ? load(this.storageKey) : [] };
  },
  computed: {
    sortLabel() {
      const o = this.sortOptions.find((x) => x.value === this.sort);
      return o ? o.text : 'Sort';
    },
    recentItems() {
      if (!this.recent.length) return [{ text: 'You have no recent searches', action: () => {} }];
      return [
        { name: 'Recent searches', items: this.recent.map((t) => ({ text: t, action: () => this.apply(t) })) },
        { bordered: true, items: [{ text: 'Clear recent searches', action: this.clearRecent }] },
      ];
    },
  },
  watch: {
    value(v) {
      this.term = v;
    },
    // Clearing the box (its × button) resets the search right away.
    term(t) {
      if (!t && this.value) this.$emit('search', '');
    },
  },
  methods: {
    apply(t) {
      this.term = t;
      this.submit();
    },
    submit() {
      const t = this.term.trim();
      if (t && this.storageKey) {
        this.recent = [t, ...this.recent.filter((x) => x !== t)].slice(0, MAX_RECENT);
        this.save();
      }
      this.$emit('search', t);
    },
    clearRecent() {
      this.recent = [];
      this.save();
    },
    save() {
      try {
        localStorage.setItem(`gitrs:recent:${this.storageKey}`, JSON.stringify(this.recent));
      } catch {
        // per-browser convenience only
      }
    },
  },
};
</script>
