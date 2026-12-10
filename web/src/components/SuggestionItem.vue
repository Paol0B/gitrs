<template>
  <div class="gl-my-3">
    <diff-file class="!gl-mb-2" :file="file" :project="project" />
    <div v-if="suggestion.applied || ctl" class="gl-flex gl-flex-wrap gl-items-center gl-gap-2">
      <gl-badge v-if="suggestion.applied" variant="success" icon="check-circle">Applied</gl-badge>
      <template v-else>
        <gl-button size="small" variant="confirm" category="secondary" :disabled="Boolean(blocker)" :title="blocker" @click="openForm([suggestion.id])">
          Apply suggestion
        </gl-button>
        <gl-button size="small" :disabled="Boolean(blocker)" :title="blocker" @click="toggleBatch">
          {{ inBatch ? 'Remove from batch' : 'Add suggestion to batch' }}
        </gl-button>
        <gl-button v-if="inBatch && ctl.batch.ids.length > 1" size="small" variant="confirm" @click="openForm(ctl.batch.ids.slice())">
          Apply {{ ctl.batch.ids.length }} suggestions
        </gl-button>
        <span v-if="blocker" class="gl-text-sm gl-text-subtle">{{ blocker }}</span>
      </template>
    </div>
    <div v-if="applying" class="gl-mt-2 gl-flex gl-flex-wrap gl-items-end gl-gap-2 gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-p-3">
      <gl-form-group label="Commit message" :label-for="`suggestion-msg-${_uid}`" class="gl-mb-0 gl-min-w-0 gl-grow">
        <gl-form-input :id="`suggestion-msg-${_uid}`" v-model="message" placeholder="Leave empty for the default message" @keydown.enter="apply" />
      </gl-form-group>
      <gl-button variant="confirm" :loading="busy" @click="apply">
        {{ applying.length > 1 ? `Apply ${applying.length} suggestions` : 'Apply' }}
      </gl-button>
      <gl-button @click="applying = null">Cancel</gl-button>
    </div>
    <p v-if="error" class="gl-mb-0 gl-mt-2 gl-text-danger">{{ error }}</p>
  </div>
</template>

<script>
import { GlBadge, GlButton, GlFormGroup, GlFormInput } from '@gitlab/ui';
import { suggestionBlocker, suggestionDiff } from '../review';
import DiffFile from './DiffFile.vue';

// A suggested change of a diff comment (E3.1) as a small diff. On an MR page (`issuable.suggestions`
// provided: batch {ids}, open, canApply, apply(ids, message)) it can be applied alone or in a batch.
export default {
  name: 'SuggestionItem',
  components: { DiffFile, GlBadge, GlButton, GlFormGroup, GlFormInput },
  inject: { issuable: { default: null } },
  props: {
    suggestion: { type: Object, required: true },
    path: { type: String, default: '' },
    project: { type: Object, required: true },
  },
  data: () => ({ applying: null, message: '', busy: false, error: '' }),
  computed: {
    ctl() {
      return (this.issuable && this.issuable.suggestions) || null;
    },
    file() {
      return Object.freeze({ old_path: this.path, new_path: this.path, diff: suggestionDiff(this.suggestion) });
    },
    blocker() {
      return suggestionBlocker(this.suggestion, this.ctl);
    },
    inBatch() {
      return this.ctl.batch.ids.includes(this.suggestion.id);
    },
  },
  methods: {
    toggleBatch() {
      const b = this.ctl.batch;
      b.ids = this.inBatch ? b.ids.filter((id) => id !== this.suggestion.id) : [...b.ids, this.suggestion.id];
    },
    openForm(ids) {
      this.applying = ids;
      this.message = '';
      this.error = '';
    },
    async apply() {
      if (this.busy) return;
      this.busy = true;
      this.error = '';
      try {
        await this.ctl.apply(this.applying, this.message.trim());
        this.applying = null;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.busy = false;
      }
    },
  },
};
</script>
