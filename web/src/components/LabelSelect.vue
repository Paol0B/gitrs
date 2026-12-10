<template>
  <gl-collapsible-listbox
    :items="items"
    :selected="value"
    :toggle-text="value.length ? value.join(', ') : placeholder"
    :searching="loading"
    :reset-button-label="value.length ? 'Clear' : ''"
    :no-results-text="labels.length ? 'No matching labels' : 'This project has no labels'"
    :block="block"
    header-text="Select labels"
    searchable
    multiple
    @shown="load"
    @hidden="creating = false; $emit('hidden')"
    @search="term = $event"
    @select="$emit('input', $event)"
    @reset="$emit('input', [])"
  >
    <template #list-item="{ item }">
      <span class="gl-flex gl-items-center gl-gap-2">
        <span class="label-dot" :style="{ backgroundColor: item.color }"></span>{{ item.text }}
      </span>
    </template>
    <template v-if="canCreate" #footer>
      <div class="gl-border-t-1 gl-border-t-solid gl-border-default gl-p-2">
        <gl-button v-if="!creating" category="tertiary" block class="!gl-justify-start" @click="openCreate">Create project label</gl-button>
        <form v-else @submit.prevent="create">
          <gl-form-input ref="name" v-model="newName" size="sm" placeholder="Label name" aria-label="Label name" />
          <div class="gl-my-2 gl-flex gl-flex-wrap gl-gap-2" role="group" aria-label="Label color">
            <button
              v-for="c in $options.COLORS"
              :key="c"
              type="button"
              class="label-swatch"
              :style="{ backgroundColor: c }"
              :title="c"
              :aria-label="c"
              :aria-pressed="String(newColor === c)"
              @click="newColor = c"
            ></button>
          </div>
          <p v-if="createError" class="gl-my-2 gl-text-sm gl-text-danger">{{ createError }}</p>
          <div class="gl-flex gl-gap-2">
            <gl-button type="submit" variant="confirm" size="small" :loading="saving" :disabled="!newName.trim()">Create</gl-button>
            <gl-button size="small" @click="creating = false">Cancel</gl-button>
          </div>
        </form>
      </div>
    </template>
  </gl-collapsible-listbox>
</template>

<script>
import { GlButton, GlCollapsibleListbox, GlFormInput } from '@gitlab/ui';
import { api } from '../api';
import { accessLevel, ACCESS, projectApi } from '../utils';

// v-model: array of label names. `creatable` offers "Create project label" to Reporter+; the new
// label is selected and emitted as "created".
export default {
  name: 'LabelSelect',
  components: { GlButton, GlCollapsibleListbox, GlFormInput },
  // GitLab's suggested label colors.
  COLORS: ['#009966', '#8fbc8f', '#3cb371', '#ed9121', '#6699cc', '#dc143c', '#5843ad', '#36454f', '#cd5b45', '#c39953'],
  props: {
    value: { type: Array, default: () => [] },
    project: { type: Object, required: true },
    block: { type: Boolean, default: false },
    placeholder: { type: String, default: 'None' },
    creatable: { type: Boolean, default: false },
  },
  data: () => ({ labels: [], loading: false, term: '', creating: false, newName: '', newColor: '#6699cc', saving: false, createError: '' }),
  computed: {
    items() {
      const t = this.term.toLowerCase();
      return this.labels
        .filter((l) => l.name.toLowerCase().includes(t))
        .map((l) => ({ value: l.name, text: l.name, color: l.color }));
    },
    canCreate() {
      return this.creatable && accessLevel(this.project) >= ACCESS.REPORTER;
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
    openCreate() {
      this.newName = this.term;
      this.createError = '';
      this.creating = true;
      this.$nextTick(() => this.$refs.name.$el.focus());
    },
    async create() {
      if (this.saving || !this.newName.trim()) return;
      this.saving = true;
      this.createError = '';
      try {
        const label = await api.post(projectApi(this.project, '/labels'), { name: this.newName.trim(), color: this.newColor });
        this.labels = [...this.labels, label];
        this.creating = false;
        this.$emit('created', label);
        this.$emit('input', [...this.value, label.name]);
      } catch (e) {
        this.createError = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
