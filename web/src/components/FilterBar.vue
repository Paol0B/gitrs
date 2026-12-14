<template>
  <div class="filter-bar" role="search">
    <gl-filtered-search
      v-if="tokens"
      v-model="local"
      class="filter-bar-tokens"
      :available-tokens="tokens"
      :placeholder="placeholder"
      :history-items="storageKey ? recentTokens : null"
      @submit="later"
      @clear="later"
      @token-complete="later"
      @token-destroy="later"
      @history-item-selected="local = [...$event]; later()"
      @clear-history="clearRecent"
    >
      <template #history-item="{ historyItem }">{{ String(historyItem) }}</template>
    </gl-filtered-search>
    <gl-disclosure-dropdown
      v-else-if="storageKey"
      :items="recentItems"
      icon="history"
      toggle-text="Recent searches"
      text-sr-only
      no-caret
      category="tertiary"
      class="filter-bar-recent"
    />
    <form v-if="!tokens" class="filter-bar-search" @submit.prevent="submit">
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
import { GlButton, GlCollapsibleListbox, GlDisclosureDropdown, GlFilteredSearch, GlIcon } from '@gitlab/ui';
import { describeTokens, normalizeTokens, TERM } from '../filters';
import { privateKey, RECENT, session } from '../session';

const MAX_RECENT = 5;
const load = (key) => {
  try {
    return JSON.parse(localStorage.getItem(privateKey(RECENT, key))) || [];
  } catch {
    return [];
  }
};

const SEARCH_DELAY = 300;
const key = (tokens) => JSON.stringify(tokens);

// GitLab-style filter band: recent searches, a search box applied on Enter, optional filter
// controls (default slot) and a sort field with a direction toggle. Emits "search" and "sort".
// With `tokens` (GlFilteredSearch token configs, see FilterToken) it is a token bar instead:
// `value` and the "filter" event are normalized token arrays; text applies while typing, tokens
// when completed or removed.
export default {
  name: 'FilterBar',
  components: { GlButton, GlCollapsibleListbox, GlDisclosureDropdown, GlFilteredSearch, GlIcon },
  props: {
    value: { type: [String, Array], default: '' },
    tokens: { type: Array, default: null },
    placeholder: { type: String, default: 'Search or filter results…' },
    // Remembers the last searches in this browser under this key.
    storageKey: { type: String, default: '' },
    sortOptions: { type: Array, default: () => [] },
    sort: { type: String, default: '' },
    direction: { type: String, default: 'desc' },
  },
  data() {
    return {
      term: this.tokens ? '' : this.value,
      recent: this.storageKey ? load(this.storageKey) : [],
      local: this.tokens ? [...this.value] : [],
      emitted: this.tokens ? normalizeTokens(this.value) : [],
      timer: null,
      owner: session.user?.id,
    };
  },
  computed: {
    sortLabel() {
      const o = this.sortOptions.find((x) => x.value === this.sort);
      return o ? o.text : 'Sort';
    },
    // Saved token arrays; toString gives the items' text and aria-labels.
    recentTokens() {
      return this.recent.map((r) => Object.assign([].concat(r), { toString: () => describeTokens(r) }));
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
      if (!this.tokens) this.term = v;
      // A change from outside (link, back button): not what this bar emitted last.
      else if (key(normalizeTokens(v)) !== key(this.emitted)) {
        this.emitted = normalizeTokens(v);
        this.local = [...v];
      }
    },
    // Clearing the box (its × button) resets the search right away.
    term(t) {
      if (!t && this.value && !this.tokens) this.$emit('search', '');
    },
    local: {
      deep: true,
      handler() {
        clearTimeout(this.timer);
        this.timer = setTimeout(this.applyText, SEARCH_DELAY);
      },
    },
  },
  beforeDestroy() {
    clearTimeout(this.timer);
    if (this.tokens) this.remember(this.emitted);
  },
  methods: {
    // Typed text only: the tokens stay as last applied until completed or removed.
    applyText() {
      const text = normalizeTokens(this.local.filter((t) => t.type === TERM));
      const next = [...this.emitted.filter((t) => typeof t !== 'string'), ...text];
      if (key(next) !== key(this.emitted)) this.emit(next, true);
    },
    // After GlFilteredSearch events, once the tokens' new values have reached `local`. These
    // searches are remembered; typed text only when the bar goes away (e.g. opening a result).
    later() {
      setTimeout(() => {
        clearTimeout(this.timer);
        const next = normalizeTokens(this.local);
        this.remember(next);
        if (key(next) !== key(this.emitted)) this.emit(next);
      });
    },
    // `typing`: only the free text changed (the parent can replace the history entry).
    emit(tokens, typing = false) {
      this.emitted = tokens;
      this.$emit('filter', tokens, typing);
    },
    remember(tokens) {
      if (!this.storageKey || !tokens.length) return;
      this.recent = [tokens, ...this.recent.filter((r) => key(r) !== key(tokens))].slice(0, MAX_RECENT);
      this.save();
    },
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
      if (session.user?.id !== this.owner) return; // signed out meanwhile: not this visitor's searches
      try {
        localStorage.setItem(privateKey(RECENT, this.storageKey), JSON.stringify(this.recent));
      } catch {
        // per-browser convenience only
      }
    },
  },
};
</script>
