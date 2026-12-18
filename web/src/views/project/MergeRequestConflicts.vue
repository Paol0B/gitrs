<template>
  <div>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="stale" variant="warning" :dismissible="false" class="gl-mb-4">
      The source or target branch changed since these conflicts were loaded. Reload them and resolve again.
      <template #actions><gl-button @click="load">Reload conflicts</gl-button></template>
    </gl-alert>
    <gl-loading-icon v-if="!data && !error" size="md" class="gl-my-5" />
    <template v-if="data">
      <h1 class="gl-mt-0 gl-text-size-h1">Resolve conflicts</h1>
      <p class="gl-text-subtle">
        <router-link :to="mrUrl">!{{ iid }}</router-link>: the resolution merges <code>{{ data.target_branch }}</code> into
        <code>{{ data.source_branch }}</code> with one commit on <code>{{ data.source_branch }}</code>.
      </p>
      <p v-if="!data.conflicts">There are no conflicts to resolve. <router-link :to="mrUrl">Back to the merge request</router-link></p>
      <template v-else-if="!data.resolvable || !data.can_push">
        <gl-alert variant="info" :dismissible="false" class="gl-mb-4">
          {{ data.reason || 'You cannot push to the source branch.' }} Resolve the conflicts locally:
        </gl-alert>
        <div class="gl-relative">
          <pre class="conflict-code gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-bg-subtle gl-p-4">{{ data.commands }}</pre>
          <gl-clipboard-button :text="data.commands" title="Copy commands" class="gl-absolute gl-right-2 gl-top-2" />
        </div>
      </template>
      <template v-else>
        <div v-for="(f, fi) in data.files" :key="f.path" class="app-card gl-mb-4">
          <div class="app-card-header gl-flex-wrap gl-font-normal">
            <file-icon :name="f.path" />
            <span class="gl-break-all gl-font-monospace gl-font-bold">{{ f.path }}</span>
            <gl-badge v-if="resolved(fi) !== null" variant="success">Resolved</gl-badge>
            <gl-badge v-else variant="warning">{{ conflictCount(f) }} conflict{{ conflictCount(f) > 1 ? 's' : '' }}</gl-badge>
            <div class="gl-grow"></div>
            <gl-button-group>
              <gl-button size="small" :selected="!state[fi].editor" @click="setMode(fi, false)">Interactive mode</gl-button>
              <gl-button size="small" :selected="state[fi].editor" @click="setMode(fi, true)">Edit inline</gl-button>
            </gl-button-group>
          </div>
          <code-editor v-if="state[fi].editor" v-model="state[fi].text" :path="f.path" :label="`Resolved content of ${f.path}`" height="24rem" />
          <div v-else class="gl-overflow-x-auto">
            <template v-for="(sec, si) in f.sections">
              <pre v-if="sec.type === 'text'" :key="si" class="conflict-code gl-px-4 gl-py-2">{{ sec.text }}</pre>
              <div v-else-if="state[fi].choices[si]" :key="si">
                <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-2 gl-px-4 gl-py-2 gl-text-sm" :class="`conflict-${state[fi].choices[si]}`">
                  <span>Using {{ state[fi].choices[si] === 'ours' ? `ours (${data.source_branch})` : `theirs (${data.target_branch})` }}</span>
                  <gl-button size="small" category="tertiary" @click="$delete(state[fi].choices, si)">Change</gl-button>
                </div>
                <pre class="conflict-code gl-px-4 gl-py-2">{{ sec[state[fi].choices[si]] }}</pre>
              </div>
              <div v-else :key="si">
                <div v-for="side in ['ours', 'theirs']" :key="side" :class="`conflict-${side}`">
                  <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-2 gl-px-4 gl-py-2 gl-text-sm gl-font-bold">
                    <span>{{ side === 'ours' ? `Ours: ${data.source_branch}` : `Theirs: ${data.target_branch}` }}</span>
                    <gl-button size="small" @click="$set(state[fi].choices, si, side)">{{ side === 'ours' ? 'Use ours' : 'Use theirs' }}</gl-button>
                  </div>
                  <pre class="conflict-code gl-px-4 gl-pb-2">{{ sec[side] }}</pre>
                </div>
              </div>
            </template>
          </div>
        </div>
        <gl-form-group label="Commit message" label-for="conflict-message">
          <gl-form-textarea id="conflict-message" v-model="message" rows="3" class="gl-font-monospace" />
        </gl-form-group>
        <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-2">
          <gl-button variant="confirm" :disabled="!ready || !message.trim()" :loading="saving" @click="submit">Commit to source branch</gl-button>
          <gl-button :to="mrUrl">Cancel</gl-button>
          <span v-if="!ready" class="gl-text-sm gl-text-subtle">Pick a side for every conflict (or remove every conflict marker in the editor) to commit.</span>
        </div>
      </template>
    </template>
  </div>
</template>

<script>
import { GlAlert, GlBadge, GlButton, GlButtonGroup, GlClipboardButton, GlFormGroup, GlFormTextarea, GlLoadingIcon } from '@gitlab/ui';
import FileIcon from '../../components/FileIcon.vue';
import { api } from '../../api';
import CodeEditor from '../../components/CodeEditor.vue';
import { hasConflictMarkers, resolveSections } from '../../review';
import { projectUrl } from '../../utils';

// Merge conflicts of a merge request resolved in the browser (E3.3): per conflict "Use ours" (source)
// / "Use theirs" (target), or the whole file in an editor.
export default {
  name: 'ProjectMergeRequestConflicts',
  components: { FileIcon, CodeEditor, GlAlert, GlBadge, GlButton, GlButtonGroup, GlClipboardButton, GlFormGroup, GlFormTextarea, GlLoadingIcon },
  props: { project: { type: Object, required: true } },
  data: () => ({ data: null, state: [], message: '', saving: false, stale: false, error: '' }),
  computed: {
    iid() {
      return this.$route.params.iid;
    },
    mrUrl() {
      return projectUrl(this.project, `/-/merge_requests/${this.iid}`);
    },
    ready() {
      return this.data.files.every((f, i) => this.resolved(i) !== null);
    },
  },
  watch: {
    iid: { handler: 'load', immediate: true },
  },
  methods: {
    async load() {
      this.data = null;
      this.stale = false;
      this.error = '';
      try {
        const data = await api.get(`/-/projects/${this.project.id}/merge_requests/${this.iid}/conflicts`);
        this.state = data.files.map(() => ({ editor: false, choices: {}, text: '' }));
        this.message = `Merge branch '${data.target_branch}' into '${data.source_branch}'`;
        this.data = Object.freeze(data);
        document.title = `Resolve conflicts (!${this.iid}) · ${this.project.name}`;
      } catch (e) {
        this.error = e.status === 404 ? 'Merge request not found.' : e.message;
      }
    },
    conflictCount(f) {
      return f.sections.filter((s) => s.type === 'conflict').length;
    },
    // The file's resolved content, or null while something is unresolved.
    resolved(i) {
      const st = this.state[i];
      if (st.editor) return hasConflictMarkers(st.text) ? null : st.text;
      return resolveSections(this.data.files[i].sections, st.choices);
    },
    // The editor starts from the interactive choices when complete, else from the file with markers.
    setMode(i, editor) {
      const st = this.state[i];
      if (editor && !st.editor) st.text = resolveSections(this.data.files[i].sections, st.choices) ?? this.data.files[i].content;
      st.editor = editor;
    },
    async submit() {
      if (!this.ready || this.saving) return;
      this.saving = true;
      this.error = '';
      try {
        await api.post(`/-/projects/${this.project.id}/merge_requests/${this.iid}/conflicts/resolve`, {
          source_sha: this.data.source_sha,
          target_sha: this.data.target_sha,
          files: this.data.files.map((f, i) => ({ path: f.path, content: this.resolved(i) })),
          commit_message: this.message.trim(),
        });
        this.$router.push(this.mrUrl).catch(() => {});
      } catch (e) {
        if (e.status === 409) this.stale = true;
        else this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
