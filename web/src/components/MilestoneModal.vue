<template>
  <gl-modal
    :visible="value"
    modal-id="milestone-form"
    :title="milestone ? 'Edit milestone' : 'New milestone'"
    :action-primary="{ text: milestone ? 'Save changes' : 'Create milestone', attributes: { variant: 'confirm', loading: saving } }"
    :action-cancel="{ text: 'Cancel' }"
    size="md"
    @change="$emit('input', $event)"
    @primary.prevent="save"
  >
    <gl-form-group label="Title" label-for="ms-title">
      <gl-form-input id="ms-title" v-model="form.title" />
    </gl-form-group>
    <div class="gl-flex gl-gap-3">
      <gl-form-group label="Start date" label-for="ms-start" class="gl-grow">
        <gl-form-input id="ms-start" v-model="form.start_date" type="date" />
      </gl-form-group>
      <gl-form-group label="Due date" label-for="ms-due" class="gl-grow">
        <gl-form-input id="ms-due" v-model="form.due_date" type="date" />
      </gl-form-group>
    </div>
    <gl-form-group label="Description">
      <markdown-editor v-model="form.description" :project="project" :rows="5" label="Description" placeholder="Write milestone description…" />
    </gl-form-group>
    <p v-if="error" class="gl-text-danger">{{ error }}</p>
  </gl-modal>
</template>

<script>
import { GlFormGroup, GlFormInput, GlModal } from '@gitlab/ui';
import { api } from '../api';
import { scopeOf } from '../utils';
import MarkdownEditor from './MarkdownEditor.vue';

// Create (milestone = null) or edit a milestone of a project or a group; v-model is the visibility. Emits "saved".
export default {
  name: 'MilestoneModal',
  components: { GlFormGroup, GlFormInput, GlModal, MarkdownEditor },
  props: {
    value: { type: Boolean, default: false },
    project: { type: Object, default: null },
    group: { type: Object, default: null },
    milestone: { type: Object, default: null },
  },
  data: () => ({ form: {}, saving: false, error: '' }),
  watch: {
    value: {
      immediate: true,
      handler(v) {
        if (!v) return;
        const m = this.milestone || {};
        this.form = { title: m.title || '', description: m.description || '', start_date: m.start_date || '', due_date: m.due_date || '' };
        this.error = '';
      },
    },
  },
  methods: {
    async save() {
      this.saving = true;
      this.error = '';
      const body = { ...this.form, start_date: this.form.start_date || null, due_date: this.form.due_date || null };
      try {
        const { api: path } = scopeOf(this);
        const saved = this.milestone ? await api.put(path(`/milestones/${this.milestone.id}`), body) : await api.post(path('/milestones'), body);
        this.$emit('input', false);
        this.$emit('saved', saved);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
