<template>
  <gl-collapsible-listbox
    :items="groups"
    :selected="value"
    :toggle-text="value || placeholder"
    :header-text="headerText"
    :searching="loading"
    :block="block"
    :toggle-class="toggleClass"
    icon="branch"
    searchable
    no-results-text="No matching branches or tags"
    @shown="load('')"
    @search="onSearch"
    @select="$emit('input', $event)"
  />
</template>

<script>
import { GlCollapsibleListbox } from '@gitlab/ui';
import { api } from '../api';
import { projectApi } from '../utils';

// Branch/tag picker with server-side search; v-model is the ref name.
export default {
  name: 'RefSelector',
  components: { GlCollapsibleListbox },
  props: {
    value: { type: String, default: '' },
    project: { type: Object, required: true },
    tags: { type: Boolean, default: true },
    placeholder: { type: String, default: 'Select branch or tag' },
    headerText: { type: String, default: 'Switch branch/tag' },
    block: { type: Boolean, default: false },
    toggleClass: { type: String, default: '' },
  },
  data: () => ({ branches: [], tagNames: [], loading: false, timer: null }),
  computed: {
    groups() {
      const opt = (n) => ({ value: n, text: n });
      const g = [{ text: 'Branches', options: this.branches.map(opt) }];
      if (this.tags) g.push({ text: 'Tags', options: this.tagNames.map(opt) });
      return g.filter((x) => x.options.length);
    },
  },
  beforeDestroy() {
    clearTimeout(this.timer);
  },
  methods: {
    onSearch(term) {
      clearTimeout(this.timer);
      this.timer = setTimeout(() => this.load(term), 250);
    },
    async load(search) {
      this.loading = true;
      try {
        const q = { search, per_page: 20 };
        const [b, t] = await Promise.all([
          api.get(projectApi(this.project, '/repository/branches'), q),
          this.tags ? api.get(projectApi(this.project, '/repository/tags'), q) : [],
        ]);
        this.branches = b.map((x) => x.name);
        this.tagNames = t.map((x) => x.name);
      } catch {
        this.branches = [];
        this.tagNames = [];
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>
