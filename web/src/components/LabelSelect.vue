<template>
  <gl-collapsible-listbox
    :items="items"
    :selected="value"
    :toggle-text="value.length ? value.join(', ') : placeholder"
    :searching="loading"
    :reset-button-label="value.length ? 'Clear' : ''"
    :block="block"
    header-text="Select labels"
    searchable
    multiple
    @shown="load"
    @search="term = $event"
    @select="$emit('input', $event)"
    @reset="$emit('input', [])"
  >
    <template #list-item="{ item }">
      <span class="gl-flex gl-items-center gl-gap-2">
        <span class="label-dot" :style="{ backgroundColor: item.color }"></span>{{ item.text }}
      </span>
    </template>
  </gl-collapsible-listbox>
</template>

<script>
import { GlCollapsibleListbox } from '@gitlab/ui';
import { api } from '../api';
import { projectApi } from '../utils';

// v-model: array of label names.
export default {
  name: 'LabelSelect',
  components: { GlCollapsibleListbox },
  props: {
    value: { type: Array, default: () => [] },
    project: { type: Object, required: true },
    block: { type: Boolean, default: false },
    placeholder: { type: String, default: 'None' },
  },
  data: () => ({ labels: [], loading: false, term: '' }),
  computed: {
    items() {
      const t = this.term.toLowerCase();
      return this.labels
        .filter((l) => l.name.toLowerCase().includes(t))
        .map((l) => ({ value: l.name, text: l.name, color: l.color }));
    },
  },
  methods: {
    async load() {
      if (this.labels.length) return;
      this.loading = true;
      try {
        this.labels = await api.all(projectApi(this.project, '/labels'));
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>
