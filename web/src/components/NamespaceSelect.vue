<template>
  <gl-form-select :id="id" :value="value" :options="options" :disabled="!loaded" @change="select" />
</template>

<script>
import { GlFormSelect } from '@gitlab/ui';
import { api } from '../api';
import { session } from '../session';

// Namespaces where the user can create projects: their own and the groups where they are Maintainer
// or Owner (administrators: every group). v-model is the namespace id; "selected" gives the namespace {id, full_path, kind} too.
// Without `placeholder`, the user's own namespace is chosen when there is no value.
export default {
  name: 'NamespaceSelect',
  components: { GlFormSelect },
  props: {
    value: { type: Number, default: null },
    id: { type: String, default: null },
    exclude: { type: Number, default: null },
    placeholder: { type: String, default: '' },
  },
  data: () => ({ namespaces: [], loaded: false }),
  computed: {
    options() {
      const list = this.namespaces.filter((n) => n.id !== this.exclude).map((n) => ({ value: n.id, text: n.full_path }));
      return this.placeholder ? [{ value: null, text: this.placeholder, disabled: true }, ...list] : list;
    },
  },
  async created() {
    try {
      const [mine, groups] = await Promise.all([api.get('/namespaces', { per_page: 100 }), api.all('/groups', { all_available: true, min_access_level: session.user.is_admin ? undefined : 40, order_by: 'path' })]);
      const own = mine.filter((n) => n.kind === 'user' && n.full_path === session.user.username);
      this.namespaces = [...own, ...groups.map((g) => ({ id: g.id, full_path: g.full_path, kind: 'group' })).sort((a, b) => a.full_path.localeCompare(b.full_path))];
    } catch {
      // No list: nothing is selected, and forms send no namespace (the server uses the user's own).
    }
    this.loaded = true;
    const start = this.namespaces.some((n) => n.id === this.value) ? this.value : !this.placeholder && this.namespaces[0] ? this.namespaces[0].id : null;
    if (start !== null) this.select(start);
  },
  methods: {
    select(id) {
      this.$emit('input', id);
      this.$emit('selected', this.namespaces.find((n) => n.id === id) || null);
    },
  },
};
</script>
