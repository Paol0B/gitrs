<template>
  <span v-if="canAct" class="gl-inline-flex gl-gap-1">
    <gl-button v-if="job.status === 'manual'" :size="size" icon="play" title="Run" aria-label="Run job" :loading="busy" @click="act('play')" />
    <gl-button v-else-if="isActive(job.status)" :size="size" icon="cancel" title="Cancel" aria-label="Cancel job" :loading="busy" @click="act('cancel')" />
    <gl-button v-else-if="['failed', 'canceled', 'success', 'skipped'].includes(job.status)" :size="size" icon="retry" title="Retry" aria-label="Retry job" :loading="busy" @click="act('retry')" />
  </span>
</template>

<script>
import { GlButton } from '@gitlab/ui';
import { api } from '../api';
import { accessLevel, ACCESS, isActive, projectApi } from '../utils';

// Play / cancel / retry button for a job. Emits "done" with the API response, or "error".
export default {
  name: 'JobActions',
  components: { GlButton },
  props: {
    project: { type: Object, required: true },
    job: { type: Object, required: true },
    size: { type: String, default: 'small' },
  },
  data: () => ({ busy: false }),
  computed: {
    canAct() {
      return accessLevel(this.project) >= ACCESS.DEVELOPER;
    },
  },
  methods: {
    isActive,
    async act(action) {
      this.busy = true;
      try {
        this.$emit('done', await api.post(projectApi(this.project, `/jobs/${this.job.id}/${action}`)));
      } catch (e) {
        this.$emit('error', e.message);
      } finally {
        this.busy = false;
      }
    },
  },
};
</script>
