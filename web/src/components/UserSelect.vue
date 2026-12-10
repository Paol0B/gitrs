<template>
  <gl-collapsible-listbox
    :items="items"
    :selected="multiple ? value.map((u) => u.id) : value[0] ? value[0].id : null"
    :multiple="multiple"
    :toggle-text="toggleText"
    :header-text="headerText"
    :searching="loading"
    :reset-button-label="value.length ? resetLabel : ''"
    :block="block"
    searchable
    @shown="load('')"
    @hidden="$emit('hidden')"
    @search="onSearch"
    @select="onSelect"
    @reset="$emit('input', [])"
  >
    <template #list-item="{ item }">
      <span class="gl-flex gl-items-center gl-gap-2">
        <gl-avatar :size="16" :src="avatarSrc(item.avatar)" :entity-name="item.text" :entity-id="item.value" />
        {{ item.text }} <span class="gl-text-subtle">@{{ item.username }}</span>
        <span v-if="busy(item.value)" class="gl-text-subtle">(Busy)</span>
      </span>
    </template>
  </gl-collapsible-listbox>
</template>

<script>
import { GlAvatar, GlCollapsibleListbox } from '@gitlab/ui';
import { api } from '../api';
import { isBusy } from '../identity';
import { loadStatus, statusOf } from '../userStatus';
import { avatarSrc, projectApi } from '../utils';

// v-model: array of user objects. With `project` searches project members, otherwise all users.
export default {
  name: 'UserSelect',
  components: { GlAvatar, GlCollapsibleListbox },
  props: {
    value: { type: Array, default: () => [] },
    project: { type: Object, default: null },
    multiple: { type: Boolean, default: true },
    headerText: { type: String, default: 'Select users' },
    placeholder: { type: String, default: 'None' },
    resetLabel: { type: String, default: 'Clear' },
    block: { type: Boolean, default: false },
  },
  data: () => ({ found: [], loading: false, timer: null }),
  computed: {
    items() {
      const byId = new Map();
      [...this.value, ...this.found].forEach((u) => byId.set(u.id, u));
      return [...byId.values()].map((u) => ({ value: u.id, text: u.name || u.username, username: u.username, avatar: u.avatar_url }));
    },
    toggleText() {
      return this.value.length ? this.value.map((u) => u.name || u.username).join(', ') : this.placeholder;
    },
  },
  watch: {
    // "(Busy)" needs each listed user's status (cached per page load).
    items(list) {
      list.forEach((u) => loadStatus(u.value));
    },
  },
  beforeDestroy() {
    clearTimeout(this.timer);
  },
  methods: {
    avatarSrc,
    busy: (id) => isBusy(statusOf(id)),
    onSearch(term) {
      clearTimeout(this.timer);
      this.timer = setTimeout(() => this.load(term), 250);
    },
    async load(term) {
      this.loading = true;
      try {
        this.found = this.project
          ? await api.get(projectApi(this.project, '/members/all'), { query: term, per_page: 20 })
          : await api.get('/users', { search: term, per_page: 20, active: true });
      } catch {
        this.found = [];
      } finally {
        this.loading = false;
      }
    },
    onSelect(sel) {
      const ids = this.multiple ? sel : [sel];
      const byId = new Map([...this.found, ...this.value].map((u) => [u.id, u]));
      this.$emit('input', ids.map((id) => byId.get(id)).filter(Boolean));
    },
  },
};
</script>
