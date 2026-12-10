<template>
  <section class="gl-mt-5 gl-rounded-base gl-border-1 gl-border-solid gl-border-default">
    <div class="gl-flex gl-items-center gl-gap-2 gl-bg-subtle gl-px-4 gl-py-2" :class="{ 'gl-border-b-1 gl-border-b-solid gl-border-default': links.length || adding }">
      <h2 class="gl-m-0 gl-text-base gl-font-bold">Linked items</h2>
      <gl-badge>{{ links.length }}</gl-badge>
      <div class="gl-grow"></div>
      <gl-button v-if="canEdit && !adding" size="small" @click="open">Add</gl-button>
    </div>
    <form v-if="adding" class="gl-border-b-1 gl-border-b-solid gl-border-default gl-p-4" @submit.prevent="add">
      <gl-form-radio-group v-model="type" :options="$options.TYPES" class="gl-mb-3" />
      <gl-form-input ref="input" v-model="refs" placeholder="#12, group/project#12 or an issue URL" aria-label="Issues to link" />
      <div class="gl-mt-3 gl-flex gl-gap-2">
        <gl-button type="submit" variant="confirm" size="small" :loading="busy" :disabled="!refs.trim()">Add</gl-button>
        <gl-button size="small" @click="adding = false">Cancel</gl-button>
      </div>
    </form>
    <p v-if="error" class="gl-m-0 gl-px-4 gl-pt-3 gl-text-danger">{{ error }}</p>
    <div v-for="g in groups" :key="g.value" class="gl-px-4 gl-py-3">
      <h3 class="gl-mb-2 gl-mt-0 gl-text-sm gl-text-subtle">{{ g.title }}</h3>
      <ul class="gl-m-0 gl-list-none gl-p-0">
        <li v-for="l in g.items" :key="l.issue_link_id" class="gl-flex gl-items-center gl-gap-2 gl-py-1">
          <gl-icon :name="l.state === 'opened' ? 'issues' : 'issue-closed'" :class="l.state === 'opened' ? 'gl-text-success' : 'gl-text-info'" :aria-label="l.state === 'opened' ? 'Open' : 'Closed'" />
          <router-link :to="localPath(l.web_url)" class="gl-min-w-0 gl-truncate">{{ l.title }}</router-link>
          <span class="gl-shrink-0 gl-text-subtle">{{ reference(l) }}</span>
          <div class="gl-grow"></div>
          <gl-button v-if="canEdit" icon="close" size="small" category="tertiary" :aria-label="`Remove link to ${reference(l)}`" title="Remove" @click="remove(l)" />
        </li>
      </ul>
    </div>
  </section>
</template>

<script>
import { GlBadge, GlButton, GlFormInput, GlFormRadioGroup, GlIcon } from '@gitlab/ui';
import { api } from '../api';
import { parseIssueRefs } from '../issuable';
import { localPath, projectApi } from '../utils';

// "Linked items" of an issue (links come from GET …/links), grouped by type; Reporter+ add and remove.
// Emits "changed".
export default {
  name: 'IssueLinks',
  components: { GlBadge, GlButton, GlFormInput, GlFormRadioGroup, GlIcon },
  TYPES: [
    { value: 'relates_to', text: 'relates to', title: 'Relates to' },
    { value: 'blocks', text: 'blocks', title: 'Blocks' },
    { value: 'is_blocked_by', text: 'is blocked by', title: 'Is blocked by' },
  ],
  props: {
    project: { type: Object, required: true },
    issue: { type: Object, required: true },
    links: { type: Array, default: () => [] },
    canEdit: { type: Boolean, default: false },
  },
  data: () => ({ adding: false, type: 'relates_to', refs: '', busy: false, error: '' }),
  computed: {
    groups() {
      return this.$options.TYPES.map((t) => ({ ...t, items: this.links.filter((l) => l.link_type === t.value) })).filter((g) => g.items.length);
    },
    linksApi() {
      return projectApi(this.project, `/issues/${this.issue.iid}/links`);
    },
  },
  methods: {
    localPath,
    reference(l) {
      return l.project_id === this.project.id ? `#${l.iid}` : (l.references && l.references.full) || `#${l.iid}`;
    },
    open() {
      this.adding = true;
      this.error = '';
      this.$nextTick(() => this.$refs.input.$el.focus());
    },
    async add() {
      const refs = parseIssueRefs(this.refs, this.project.path_with_namespace);
      if (!refs || !refs.length) {
        this.error = 'Use #12, group/project#12 or an issue URL.';
        return;
      }
      this.busy = true;
      this.error = '';
      const failed = [];
      for (const r of refs) {
        try {
          await api.post(this.linksApi, { target_project_id: r.project, target_issue_iid: r.iid, link_type: this.type });
        } catch (e) {
          failed.push(`${r.project === this.project.path_with_namespace ? '' : r.project}#${r.iid}: ${e.status === 409 ? 'already linked' : e.message}`);
        }
      }
      this.busy = false;
      if (failed.length) this.error = failed.join('; ');
      else {
        this.refs = '';
        this.adding = false;
      }
      this.$emit('changed');
    },
    async remove(l) {
      this.error = '';
      try {
        await api.del(`${this.linksApi}/${l.issue_link_id}`);
        this.$emit('changed');
      } catch (e) {
        this.error = e.message;
      }
    },
  },
};
</script>
