<template>
  <div>
    <page-header title="Labels" description="Labels categorize issues and merge requests and make them easy to filter.">
      <template v-if="canManage" #actions>
        <gl-button variant="confirm" @click="openForm(null)">New label</gl-button>
      </template>
    </page-header>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <empty-state v-else-if="!labels.length" illustration="labels" title="There are no labels yet" description="Labels help you organize and filter issues and merge requests.">
      <gl-button v-if="canManage" variant="confirm" @click="openForm(null)">New label</gl-button>
    </empty-state>
    <ul v-else class="app-list">
      <li v-for="l in labels" :key="l.id" class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-border-b-1 gl-border-b-solid gl-border-default gl-px-4 gl-py-3 last:gl-border-b-0">
        <div class="gl-w-30"><label-badge :name="l.name" :labels="labels" /></div>
        <div class="gl-min-w-0 gl-grow gl-text-subtle">{{ l.description }}</div>
        <router-link :to="{ path: url('/-/issues'), query: { labels: l.name } }" class="gl-text-sm">
          {{ l.open_issues_count || 0 }} open issues
        </router-link>
        <router-link :to="{ path: url('/-/merge_requests'), query: { labels: l.name } }" class="gl-text-sm">
          {{ l.open_merge_requests_count || 0 }} open merge requests
        </router-link>
        <template v-if="canManage">
          <gl-button size="small" icon="pencil" :aria-label="`Edit ${l.name}`" title="Edit" @click="openForm(l)" />
          <gl-button size="small" icon="remove" variant="danger" category="secondary" :aria-label="`Delete ${l.name}`" title="Delete" @click="remove(l)" />
        </template>
      </li>
    </ul>

    <gl-modal v-model="showForm" modal-id="label-form" :title="editing ? 'Edit label' : 'New label'" :action-primary="{ text: editing ? 'Save changes' : 'Create label', attributes: { variant: 'confirm', loading: saving } }" :action-cancel="{ text: 'Cancel' }" @primary.prevent="save">
      <gl-form-group label="Title" label-for="label-name">
        <gl-form-input id="label-name" v-model="form.name" />
      </gl-form-group>
      <gl-form-group label="Description" label-for="label-desc">
        <gl-form-input id="label-desc" v-model="form.description" />
      </gl-form-group>
      <gl-form-group label="Background color" label-for="label-color">
        <div class="gl-flex gl-items-center gl-gap-3">
          <input id="label-color" v-model="form.color" type="color" class="gl-h-7 gl-w-10 gl-border-0 gl-bg-transparent gl-p-0" />
          <gl-form-input v-model="form.color" class="gl-w-15" aria-label="Color hex value" />
          <gl-label :background-color="form.color" :title="form.name || 'Preview'" />
        </div>
      </gl-form-group>
      <p v-if="formError" class="gl-text-danger">{{ formError }}</p>
    </gl-modal>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlFormGroup, GlFormInput, GlLabel, GlLoadingIcon, GlModal } from '@gitlab/ui';
import { api } from '../../api';
import PageHeader from '../../components/PageHeader.vue';
import { confirmAction } from '../../confirm';
import LabelBadge from '../../components/LabelBadge.vue';
import EmptyState from '../../components/EmptyState.vue';
import { accessLevel, ACCESS, projectApi, projectUrl } from '../../utils';

export default {
  name: 'ProjectLabels',
  components: { PageHeader, EmptyState, GlAlert, GlButton, GlFormGroup, GlFormInput, GlLabel, GlLoadingIcon, GlModal, LabelBadge },
  props: { project: { type: Object, required: true } },
  data: () => ({ labels: [], loading: true, error: '', showForm: false, editing: null, form: {}, saving: false, formError: '' }),
  computed: {
    canManage() {
      return accessLevel(this.project) >= ACCESS.REPORTER;
    },
  },
  created() {
    this.load();
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    async load() {
      this.loading = true;
      try {
        this.labels = await api.all(projectApi(this.project, '/labels'), { with_counts: true });
      } catch (e) {
        this.error = e.message;
      } finally {
        this.loading = false;
      }
    },
    openForm(label) {
      this.editing = label;
      this.form = label ? { name: label.name, description: label.description || '', color: label.color } : { name: '', description: '', color: '#6699cc' };
      this.formError = '';
      this.showForm = true;
    },
    async save() {
      this.saving = true;
      this.formError = '';
      try {
        if (this.editing) {
          await api.put(projectApi(this.project, `/labels/${this.editing.id}`), { new_name: this.form.name, description: this.form.description, color: this.form.color });
        } else {
          await api.post(projectApi(this.project, '/labels'), this.form);
        }
        this.showForm = false;
        this.load();
      } catch (e) {
        this.formError = e.message;
      } finally {
        this.saving = false;
      }
    },
    async remove(l) {
      if (!(await confirmAction({ title: 'Delete label', body: `Delete label "${l.name}"? It will be removed from all issues and merge requests.`, ok: 'Delete label' }))) return;
      try {
        await api.del(projectApi(this.project, `/labels/${l.id}`));
        this.load();
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
