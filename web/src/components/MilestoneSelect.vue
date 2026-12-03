<template>
  <gl-collapsible-listbox
    :items="items"
    :selected="value ? value.id : null"
    :toggle-text="value ? value.title : placeholder"
    :searching="loading"
    :reset-button-label="value ? 'Remove' : ''"
    :block="block"
    header-text="Select milestone"
    searchable
    @shown="load"
    @search="term = $event"
    @select="$emit('input', milestones.find((m) => m.id === $event) || null)"
    @reset="$emit('input', null)"
  />
</template>

<script>
import { GlCollapsibleListbox } from '@gitlab/ui';
import { api } from '../api';
import { projectApi } from '../utils';

// v-model: milestone object or null (active milestones are offered).
export default {
  name: 'MilestoneSelect',
  components: { GlCollapsibleListbox },
  props: {
    value: { type: Object, default: null },
    project: { type: Object, required: true },
    block: { type: Boolean, default: false },
    placeholder: { type: String, default: 'None' },
  },
  data: () => ({ milestones: [], loading: false, term: '' }),
  computed: {
    items() {
      const t = this.term.toLowerCase();
      return this.milestones.filter((m) => m.title.toLowerCase().includes(t)).map((m) => ({ value: m.id, text: m.title }));
    },
  },
  methods: {
    async load() {
      if (this.milestones.length) return;
      this.loading = true;
      try {
        this.milestones = await api.all(projectApi(this.project, '/milestones'), { state: 'active' });
      } finally {
        this.loading = false;
      }
    },
  },
};
</script>
