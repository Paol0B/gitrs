<template>
  <div class="gl-max-w-limited">
    <h1 class="gl-mt-0 gl-text-size-h1">{{ sid ? 'Edit pipeline schedule' : 'New pipeline schedule' }}</h1>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <gl-form v-else @submit.prevent="save">
      <gl-form-group label="Description" label-for="ps-desc">
        <gl-form-input id="ps-desc" v-model="form.description" required />
      </gl-form-group>
      <gl-form-group label="Interval pattern">
        <gl-form-radio-group v-model="preset" :options="presets" stacked />
        <gl-form-input
          v-if="preset === 'custom'"
          v-model="form.cron"
          class="gl-mt-2 gl-w-30 gl-font-monospace"
          placeholder="0 4 * * 1-5"
          aria-label="Custom cron pattern"
          required
        />
        <p v-if="preset === 'custom'" class="gl-mb-0 gl-mt-1 gl-text-sm gl-text-subtle">Five fields: minute, hour, day of month, month, day of week.</p>
      </gl-form-group>
      <gl-form-group label="Cron time zone" label-for="ps-tz">
        <gl-collapsible-listbox
          toggle-id="ps-tz"
          :items="zoneItems"
          :selected="form.cron_timezone"
          :toggle-text="form.cron_timezone"
          header-text="Select a time zone"
          searchable
          no-results-text="No matching time zone"
          @search="zoneSearch = $event"
          @select="form.cron_timezone = $event"
        />
      </gl-form-group>
      <gl-form-group label="Target branch or tag">
        <ref-selector v-model="form.ref" :project="project" />
      </gl-form-group>
      <gl-form-group label="Variables" description="Passed to the scheduled pipelines; they override project variables with the same key.">
        <div v-for="(v, i) in variables" :key="i" class="gl-mb-2 gl-flex gl-flex-wrap gl-gap-2">
          <gl-form-select v-model="v.variable_type" :options="types" class="gl-w-15" aria-label="Variable type" />
          <gl-form-input v-model="v.key" placeholder="Input variable key" class="gl-w-30" aria-label="Variable key" />
          <gl-form-input v-model="v.value" placeholder="Input variable value" class="gl-min-w-30 gl-grow" aria-label="Variable value" />
          <gl-button icon="remove" category="tertiary" aria-label="Remove variable" @click="variables.splice(i, 1)" />
        </div>
        <gl-button icon="plus" size="small" @click="addVariable">Add variable</gl-button>
      </gl-form-group>
      <gl-form-checkbox v-model="form.active" class="gl-mb-5">Activated</gl-form-checkbox>
      <div class="gl-flex gl-gap-2">
        <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!form.ref">{{ sid ? 'Save changes' : 'Create pipeline schedule' }}</gl-button>
        <gl-button :to="url('/-/pipeline_schedules')">Cancel</gl-button>
      </div>
    </gl-form>
  </div>
</template>

<script>
import {
  GlAlert, GlButton, GlCollapsibleListbox, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormRadioGroup, GlFormSelect, GlLoadingIcon,
} from '@gitlab/ui';
import { api } from '../../api';
import { CRON_PRESETS, cronPreset, scheduleVarOps, timeZones } from '../../ci';
import RefSelector from '../../components/RefSelector.vue';
import { projectApi, projectUrl } from '../../utils';

const browserZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';

// New / edit pipeline schedule. The API has no bulk variables field: variables are diffed and
// sent one call each after the schedule is saved.
export default {
  name: 'ProjectPipelineScheduleForm',
  components: {
    GlAlert, GlButton, GlCollapsibleListbox, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormRadioGroup, GlFormSelect, GlLoadingIcon, RefSelector,
  },
  props: { project: { type: Object, required: true } },
  data: () => ({
    form: {}, preset: 'daily', variables: [], original: [], createdId: null, zoneSearch: '', loading: false, saving: false, error: '',
    presets: [...CRON_PRESETS.map(({ value, text }) => ({ value, text })), { value: 'custom', text: 'Custom' }],
    types: [{ value: 'env_var', text: 'Variable' }, { value: 'file', text: 'File' }],
  }),
  computed: {
    sid() {
      return this.$route.params.sid || null;
    },
    zoneItems() {
      const q = this.zoneSearch.toLowerCase();
      return timeZones(this.form.cron_timezone).filter((z) => z.toLowerCase().includes(q)).map((z) => ({ value: z, text: z }));
    },
  },
  watch: {
    sid: { handler: 'init', immediate: true },
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    base(s = '') {
      return projectApi(this.project, `/pipeline_schedules${s}`);
    },
    addVariable() {
      this.variables.push({ variable_type: 'env_var', key: '', value: '' });
    },
    async init() {
      this.error = '';
      this.createdId = null;
      if (!this.sid) {
        this.form = { description: '', cron: CRON_PRESETS[0].cron, cron_timezone: browserZone(), ref: this.project.default_branch || '', active: true };
        this.preset = cronPreset(this.form.cron);
        this.original = [];
        this.variables = [];
        this.addVariable();
        return;
      }
      this.loading = true;
      try {
        const s = await api.get(this.base(`/${this.sid}`));
        this.form = { description: s.description, cron: s.cron, cron_timezone: s.cron_timezone, ref: s.ref, active: s.active };
        this.preset = cronPreset(s.cron);
        this.original = s.variables || [];
        this.variables = this.original.map((v) => ({ ...v, value: v.value ?? '' }));
      } catch (e) {
        this.error = e.status === 404 ? 'Pipeline schedule not found.' : e.message;
      } finally {
        this.loading = false;
      }
    },
    async varOp(id, op) {
      const path = this.base(`/${id}/variables`);
      if (op.method === 'del') await api.del(`${path}/${encodeURIComponent(op.key)}`);
      else if (op.method === 'post') await api.post(path, op.body);
      else await api.put(`${path}/${encodeURIComponent(op.key)}`, op.body);
    },
    async save() {
      this.saving = true;
      this.error = '';
      const preset = CRON_PRESETS.find((p) => p.value === this.preset);
      const body = { ...this.form, description: this.form.description.trim(), cron: preset ? preset.cron : this.form.cron.trim() };
      let id = this.sid || this.createdId;
      try {
        const s = id ? await api.put(this.base(`/${id}`), body) : await api.post(this.base(), body);
        id = s.id;
        this.createdId = s.id;
        for (const op of scheduleVarOps(this.original, this.variables)) await this.varOp(id, op);
        this.$router.push(this.url('/-/pipeline_schedules')).catch(() => {});
      } catch (e) {
        this.error = e.message;
        // The schedule may be saved with only some variables: resync so a retry sends the rest.
        if (id) this.original = (await api.get(this.base(`/${id}`)).catch(() => ({ variables: this.original }))).variables || [];
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
