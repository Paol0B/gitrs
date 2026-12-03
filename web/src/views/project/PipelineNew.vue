<template>
  <div class="gl-max-w-limited">
    <h1 class="gl-mt-0 gl-text-size-h1">Run pipeline</h1>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-form @submit.prevent="run">
      <gl-form-group label="Run for branch name or tag">
        <ref-selector v-model="ref" :project="project" />
      </gl-form-group>
      <gl-form-group label="Variables" description="Variables specified here override project variables with the same key.">
        <div v-for="(v, i) in variables" :key="i" class="gl-mb-2 gl-flex gl-flex-wrap gl-gap-2">
          <gl-form-select v-model="v.variable_type" :options="types" class="gl-w-15" aria-label="Variable type" />
          <gl-form-input v-model="v.key" placeholder="Input variable key" class="gl-w-30" aria-label="Variable key" />
          <gl-form-input v-model="v.value" placeholder="Input variable value" class="gl-min-w-30 gl-grow" aria-label="Variable value" />
          <gl-button icon="remove" category="tertiary" aria-label="Remove variable" @click="variables.splice(i, 1)" />
        </div>
        <gl-button icon="plus" size="small" @click="add">Add variable</gl-button>
      </gl-form-group>
      <div class="gl-flex gl-gap-2">
        <gl-button type="submit" variant="confirm" :loading="running" :disabled="!ref">Run pipeline</gl-button>
        <gl-button :to="url('/-/pipelines')">Cancel</gl-button>
      </div>
    </gl-form>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormSelect } from '@gitlab/ui';
import { api } from '../../api';
import RefSelector from '../../components/RefSelector.vue';
import { projectApi, projectUrl } from '../../utils';

export default {
  name: 'ProjectPipelineNew',
  components: { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormSelect, RefSelector },
  props: { project: { type: Object, required: true } },
  data() {
    return {
      ref: this.$route.query.ref || this.project.default_branch || '',
      variables: [{ variable_type: 'env_var', key: '', value: '' }],
      types: [{ value: 'env_var', text: 'Variable' }, { value: 'file', text: 'File' }],
      running: false,
      error: '',
    };
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    add() {
      this.variables.push({ variable_type: 'env_var', key: '', value: '' });
    },
    async run() {
      this.running = true;
      this.error = '';
      try {
        const variables = this.variables.filter((v) => v.key.trim()).map((v) => ({ ...v, key: v.key.trim() }));
        const p = await api.post(projectApi(this.project, '/pipeline'), { ref: this.ref, variables });
        this.$router.push(this.url(`/-/pipelines/${p.id}`)).catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.running = false;
      }
    },
  },
};
</script>
