<template>
  <div class="page gl-max-w-limited">
    <h1 class="gl-mt-0 gl-text-size-h1">Create a project</h1>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-form @submit.prevent="submit">
      <gl-form-group label="Project name" label-for="name">
        <gl-form-input id="name" v-model="name" required autofocus @input="syncPath" />
      </gl-form-group>
      <gl-form-group label="Namespace" label-for="namespace" description="Your personal namespace, or a group where you are a Maintainer or Owner.">
        <namespace-select id="namespace" v-model="namespaceId" @selected="namespace = $event" />
      </gl-form-group>
      <gl-form-group label="Project URL" label-for="path" description="Letters, digits, '_', '-' and '.'.">
        <gl-form-input-group id="path" v-model="path" @input="pathEdited = true">
          <template #prepend>
            <gl-input-group-text>{{ session.externalUrl }}/{{ namespace ? namespace.full_path : session.user.username }}/</gl-input-group-text>
          </template>
        </gl-form-input-group>
      </gl-form-group>
      <gl-form-group label="Project description (optional)" label-for="desc">
        <gl-form-textarea id="desc" v-model="description" rows="3" />
      </gl-form-group>
      <gl-form-group label="Visibility level" :description="namespace && namespace.kind === 'group' ? 'A project cannot be more visible than its group.' : ''">
        <gl-form-radio-group v-model="visibility" :options="visibilities" />
      </gl-form-group>
      <gl-form-checkbox v-model="readme" class="gl-mb-5">Initialize repository with a README</gl-form-checkbox>
      <div class="gl-flex gl-gap-2">
        <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!name.trim() || !path.trim()">Create project</gl-button>
        <gl-button to="/dashboard/projects">Cancel</gl-button>
      </div>
    </gl-form>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormInputGroup, GlFormRadioGroup, GlFormTextarea, GlInputGroupText } from '@gitlab/ui';
import { api } from '../../api';
import NamespaceSelect from '../../components/NamespaceSelect.vue';
import { session } from '../../session';
import { compact, slugify } from '../../utils';

// /projects/new, or /projects/new?namespace_id=<group id> from a group page.
export default {
  name: 'NewProject',
  components: { GlAlert, GlButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormInputGroup, GlFormRadioGroup, GlFormTextarea, GlInputGroupText, NamespaceSelect },
  data: (vm) => ({
    session, namespaceId: Number(vm.$route.query.namespace_id) || null, namespace: null, name: '', path: '', pathEdited: false, description: '', visibility: 'private', readme: true, saving: false, error: '',
    visibilities: [
      { value: 'private', text: 'Private: only you and invited members can see the project' },
      { value: 'internal', text: 'Internal: any signed-in user can see the project' },
      { value: 'public', text: 'Public: anyone can see the project, without signing in' },
    ],
  }),
  methods: {
    syncPath() {
      if (!this.pathEdited) this.path = slugify(this.name);
    },
    async submit() {
      this.saving = true;
      this.error = '';
      try {
        const p = await api.post('/projects', compact({
          name: this.name.trim(),
          path: this.path.trim(),
          namespace_id: this.namespaceId,
          description: this.description,
          visibility: this.visibility,
          initialize_with_readme: this.readme,
        }));
        this.$router.push(`/${p.path_with_namespace}`).catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
